//! Parse a finite subset of TikZ in drawing order. All dimensions are in cm
//! until fitting into a column. Unsupported input keeps the entire figure
//! available for review, including commands after the last recognised path.
mod bend;
mod calc;
mod cd;
pub(super) mod coordinates;
mod labels;
pub(super) use labels::plain_label;
mod loops;
pub(super) mod nodes;
mod overlay;
pub(super) mod picture;
mod sketch;
use super::{command, group, option, skip_option, theme};
use bend::{Cubic, Route};
use labels::Label;
use std::{collections::BTreeMap, fmt::Write};
type Point = (f64, f64);
type Color = theme::Color;
fn ink([r, g, b]: Color) -> String {
    format!("ink({r},{g},{b})")
}
fn value<'a>(opts: &'a str, name: &str) -> Option<&'a str> {
    opts.split(',')
        .filter_map(|s| s.trim().split_once('='))
        .find(|p| p.0.trim() == name)
        .map(|v| v.1.trim())
}
fn has(opts: &str, key: &str) -> bool {
    opts.split(',').any(|s| s.trim() == key)
}
fn length(s: &str) -> Option<f64> {
    let s = s.trim();
    for (unit, k) in [("cm", 1.), ("mm", 0.1), ("pt", 2.54 / 72.27)] {
        if let Some(n) = s.strip_suffix(unit) {
            return Some(num(n)? * k);
        }
    }
    num(s)
}
fn styles(opts: &str, picture: &str, source: &str) -> Option<String> {
    let mut result = opts.to_string();
    for key in opts
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b' '))
    {
        let marker = format!("{key}/.style=");
        let Some((_, t)) = picture
            .split_once(&marker)
            .or_else(|| source.split_once(&marker))
        else {
            continue;
        };
        let (spec, _) = group(t)?;
        if spec.contains('#') || result.len() + spec.len() > 4096 {
            return None;
        }
        result.push(',');
        result.push_str(spec);
    }
    Some(result)
}
fn num(s: &str) -> Option<f64> {
    let n = s.trim().parse::<f64>().ok()?;
    (n.abs() <= 100.).then_some(n)
}
// TikZ applies these to both numeric and dimensioned coordinates, not to
// line widths or node fonts. Repeated keys compose in the same picture.
fn scale_axes(scale: &mut [f64; 2], key: &str, value: &str) -> Option<()> {
    let factor = num(value)?;
    for (i, k) in ["xscale", "yscale"].into_iter().enumerate() {
        if key == k || key == "scale" {
            scale[i] *= factor;
            if !(0.05..=12.).contains(&scale[i]) {
                return None;
            }
        }
    }
    Some(())
}
fn pair(s: &str) -> Option<(&str, &str)> {
    let t = s.trim_start().strip_prefix('(')?;
    if let Some(t) = t.strip_prefix('$') {
        t.split_once("$)")
    } else {
        // Braced numeric components may contain function calls.
        super::parentheses(s)
    }
}
fn polar(angle: &str) -> Option<(f64, f64)> {
    let radians = angle.trim().parse::<f64>().ok()?.to_radians();
    radians.is_finite().then(|| radians.sin_cos())
}
fn coords(s: &str) -> Option<Point> {
    if let Some((theta, r)) = s.split_once(':') {
        let (sin, cos) = polar(theta)?;
        let radius = num(r)?;
        return Some((radius * cos, radius * sin));
    }
    let (x, y) = s.split_once(',')?;
    let coordinate = |s: &str| {
        if s.ends_with("cm") || s.ends_with("mm") || s.ends_with("pt") {
            length(s)
        } else {
            calc::eval(s, None)
        }
    };
    Some((coordinate(x)?, coordinate(y)?))
}
fn offset((x, y): Point, (u, v): Point) -> Point {
    (x + u, y + v)
}
fn mean((x, y): Point, (u, v): Point) -> Point {
    ((x + u) / 2., (y + v) / 2.)
}
#[derive(Clone, Copy)]
struct Node {
    p: Point,
    rx: f64,
    ry: f64,
}
impl Node {
    fn towards(self, target: Point) -> Point {
        let dx = target.0 - self.p.0;
        let dy = target.1 - self.p.1;
        let scale = (self.rx / dx.abs()).min(self.ry / dy.abs());
        if scale.is_finite() && scale < 1. {
            offset(self.p, (dx * scale, dy * scale))
        } else {
            self.p
        }
    }
}
enum Shape {
    Circle(Point, f64),
    Ellipse(Point, f64, f64),
    Rounded(Point, Point, f64),
    Cubic(Cubic, bool, bool),
    Rect(Point, Point),
    Path(Vec<Point>, bool),
    Line(Point, Point, bool, bool),
    Caption(Point, Label),
}
struct Item {
    shape: Shape,
    stroke: Option<Color>,
    fill: Option<Color>,
    pen: usize,
    dash: bool,
}
#[derive(Clone, Copy)]
pub(super) struct Column {
    pub width: f64,
    pub height: f64,
    pub class: u8,
    pub em: f64,
    pub ja_scale: f64,
}
struct Scene<'a> {
    column: Option<Column>,
    inset: f64,
    source: &'a str,
    fg: Color,
    nodes: BTreeMap<String, Node>,
    items: Vec<Item>,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    scale: f64,
    node_font: Option<f64>,
    unit: Point,
    origin: Point,
}
impl Scene<'_> {
    fn color(&self, opts: &str) -> Color {
        opts.split(',')
            .find_map(|k| theme::color(self.source, k))
            .unwrap_or(self.fg)
    }
    fn bounds(&mut self, (x, y): Point) {
        self.x0 = self.x0.min(x);
        self.x1 = self.x1.max(x);
        self.y0 = self.y0.min(y);
        self.y1 = self.y1.max(y);
    }
    fn add(&mut self, shape: Shape, stroke: Option<Color>, fill: Option<Color>, opts: &str) {
        // fit(10) fixes the drawing em at 10 PDF points. Pen widths
        // stay physical lengths when the coordinate system is resized.
        let width = value(opts, "line width")
            .and_then(super::layout::points)
            .unwrap_or_else(|| {
                [
                    ("ultra thin", 0.1),
                    ("very thin", 0.2),
                    ("thin", 0.4),
                    ("semithick", 0.6),
                    ("thick", 0.8),
                    ("very thick", 1.2),
                    ("ultra thick", 1.6),
                ]
                .into_iter()
                .find(|(key, _)| has(opts, key))
                .map_or(0.4, |(_, n)| n)
            });
        let pen = (width * 100.).round().clamp(1., 1600.) as usize;
        let radius = value(opts, "rounded corners")
            .and_then(length)
            .unwrap_or_else(|| {
                if has(opts, "rounded corners") {
                    4. * 2.54 / 72.27
                } else {
                    0.
                }
            });
        let shape = match shape {
            Shape::Rect(a, b) if radius > 0. => Shape::Rounded(a, b, radius),
            other => other,
        };
        // Drawing ink is opaque. Approximate explicit transparency against
        // the page, leaving a solid centre stroke visible on a tinted band.
        let tint = |key: &str, ink: Color| {
            let Some(alpha) = value(opts, key)
                .or_else(|| value(opts, "opacity"))
                .and_then(num)
            else {
                return ink;
            };
            let bg = self
                .background()
                .or_else(|| theme::color(self.source, "tsbg"))
                .unwrap_or([255; 3]);
            std::array::from_fn(|i| {
                (f64::from(bg[i]) + (f64::from(ink[i]) - f64::from(bg[i])) * alpha.clamp(0., 1.))
                    .round() as u8
            })
        };
        self.items.push(Item {
            shape,
            stroke: stroke.map(|c| tint("draw opacity", c)),
            fill: fill.map(|c| tint("fill opacity", c)),
            pen,
            dash: has(opts, "dashed"),
        });
    }
    fn point(&self, s: &str) -> Option<(Point, Option<Node>)> {
        for (op, vertical) in [(" |- ", true), (" -| ", false)] {
            if let Some((left, right)) = s.split_once(op) {
                let a = self.nodes.get(left.trim())?.p;
                let b = if let Some((name, side)) = right.trim().split_once('.') {
                    if side.contains(' ') {
                        return None;
                    }
                    if !self.nodes.contains_key(name) {
                        return None;
                    }
                    self.point(right.trim())?.0
                } else {
                    self.nodes.get(right.trim())?.p
                };
                return Some((if vertical { (a.0, b.1) } else { (b.0, a.1) }, None));
            }
        }
        if let Some((shift, target)) = option(s) {
            if target.starts_with(['[', '(']) {
                return None;
            }
            let mut p = self.point(target)?.0;
            for field in shift.split(',') {
                let (k, v) = field.trim().split_once('=')?;
                match k {
                    "xshift" => p.0 += length(v)?,
                    "yshift" => p.1 += length(v)?,
                    _ => return None,
                }
            }
            return Some((p, None));
        }
        if let Some(t) = s.strip_prefix('(') {
            let (origin, t) = t.split_once(')')?;
            if origin.starts_with('(') {
                return None;
            }
            if let Some(t) = t.strip_prefix("!0.5!") {
                let (other, tail) = pair(t)?;
                if !tail.trim().is_empty() || other.starts_with('(') {
                    return None;
                }
                return Some((mean(self.point(origin)?.0, self.point(other)?.0), None));
            }
            let (delta, t) = pair(t.trim_start().strip_prefix('+')?)?;
            if !t.trim().is_empty() {
                return None;
            }
            return Some((offset(self.point(origin)?.0, self.position(delta)?), None));
        }
        if let Some((name, side)) = s.split_once('.') {
            if let Some(n) = self.nodes.get(name) {
                return Some((
                    offset(
                        n.p,
                        match side {
                            "north east" => (n.rx, n.ry),
                            "north west" => (-n.rx, n.ry),
                            "south east" => (n.rx, -n.ry),
                            "south west" => (-n.rx, -n.ry),
                            "center" => (0., 0.),
                            "south" => (0., -n.ry),
                            "north" => (0., n.ry),
                            "east" => (n.rx, 0.),
                            "west" => (-n.rx, 0.),
                            _ => return None,
                        },
                    ),
                    None,
                ));
            }
        }
        if let Some(n) = self.nodes.get(s) {
            return Some((n.p, Some(*n)));
        }
        Some((offset(self.origin, self.position(s)?), None))
    }
    fn position(&self, s: &str) -> Option<Point> {
        let (x, y) = coords(s)?;
        Some((x * self.unit.0, y * self.unit.1))
    }
    fn caption(&mut self, opts: &str, mut p: Point, body: &str, id: Option<&str>) -> Option<()> {
        let label = Label::parse(body, opts, self.source, self.node_font, self.column)?;
        let dim = |key| value(opts, key).and_then(length).unwrap_or(0.);
        let inner = value(opts, "inner sep").and_then(length);
        let mut rx = (label.width.max(dim("text width")) / 2. + inner.unwrap_or(0.125))
            .max(dim("minimum width") / 2.);
        let mut ry = (if body.trim().is_empty() {
            0.
        } else {
            label.height / 2.
        } + inner.unwrap_or(0.10))
        .max(dim("minimum height") / 2.);
        let circle = has(opts, "circle");
        if circle {
            let r = rx.hypot(ry).max(dim("minimum size") / 2.);
            rx = r;
            ry = r;
        }
        for (d, dx, dy) in [
            ("right", 1., 0.),
            ("left", -1., 0.),
            ("below", 0., -1.),
            ("above", 0., 1.),
        ] {
            if let Some(relation) = value(opts, d) {
                if !relation.contains("of ") {
                    let gap = length(relation)?;
                    p = offset(p, (dx * (gap + rx), dy * (gap + ry)));
                    continue;
                }
                let (distance, other) = relation.split_once("of ")?;
                let gap = if distance.is_empty() {
                    0.56
                } else {
                    length(distance)?
                };
                let target = other.trim();
                let n = if let Some(t) = target.strip_prefix('$').and_then(|t| t.strip_suffix('$'))
                {
                    Node {
                        p: self.point(t)?.0,
                        rx: 0.,
                        ry: 0.,
                    }
                } else {
                    *self.nodes.get(target)?
                };
                p = offset(n.p, (dx * (n.rx + gap + rx), dy * (n.ry + gap + ry)));
            } else if has(opts, d)
                || (d == "right" && has(opts, "anchor=west"))
                || (d == "left" && has(opts, "anchor=east"))
                || (d == "above" && has(opts, "above left"))
            {
                p = offset(p, (dx * rx, dy * ry));
            }
        }
        if let Some(name) = id {
            if self.nodes.insert(name.into(), Node { p, rx, ry }).is_some() {
                return None;
            }
        }
        let a = offset(p, (-rx, -ry));
        let b = offset(p, (rx, ry));
        self.bounds(a);
        self.bounds(b);
        let edge = if let Some(k) = value(opts, "draw") {
            Some(theme::color(self.source, k)?)
        } else if has(opts, "draw") {
            Some(self.color(opts))
        } else {
            None
        };
        let fill = value(opts, "fill")
            .and_then(|k| theme::color(self.source, k))
            .or_else(|| has(opts, "fill").then(|| self.color(opts)));
        if edge.is_some() || fill.is_some() {
            let shape = if circle {
                Shape::Circle(p, rx)
            } else if has(opts, "ellipse") {
                Shape::Ellipse(p, rx, ry)
            } else {
                Shape::Rect(a, b)
            };
            self.add(shape, edge, fill, opts);
        }
        if !body.trim().is_empty() {
            let color = value(opts, "text")
                .and_then(|k| theme::color(self.source, k))
                .unwrap_or_else(|| self.color(opts));
            self.add(Shape::Caption(p, label), Some(color), None, opts);
        } else if id.is_none() && fill.is_none() && edge.is_none() {
            return None;
        }
        Some(())
    }
    fn node(&mut self, opts: &str, mut rest: &str) -> Option<()> {
        if let Some(mut names) = value(opts, "fit") {
            if !rest.trim().eq("{}") || names.is_empty() {
                return None;
            }
            let pad = value(opts, "inner sep").and_then(length).unwrap_or(0.1);
            let mut a = (f64::INFINITY, f64::INFINITY);
            let mut b = (f64::NEG_INFINITY, f64::NEG_INFINITY);
            while !names.is_empty() {
                let (name, t) = pair(names)?;
                let n = self.nodes.get(name)?;
                a = (a.0.min(n.p.0 - n.rx - pad), a.1.min(n.p.1 - n.ry - pad));
                b = (b.0.max(n.p.0 + n.rx + pad), b.1.max(n.p.1 + n.ry + pad));
                names = t.trim_start();
            }
            let pen = value(opts, "draw")
                .and_then(|k| theme::color(self.source, k))
                .unwrap_or(self.fg);
            self.bounds(a);
            self.bounds(b);
            self.add(Shape::Rect(a, b), Some(pen), None, opts);
            if let Some(text) = value(opts, "label") {
                let (text, _) = group(text)?;
                let (pos, content) = skip_option(text).split_once(':')?;
                let y = match pos.trim() {
                    "above" => b.1,
                    "below" => a.1,
                    _ => return None,
                };
                self.caption(pos, ((a.0 + b.0) / 2., y), content.trim(), None)?;
            }
            return Some(());
        }
        let mut id = None;
        if let Some((name, t)) = pair(rest) {
            id = Some(name);
            rest = t.trim_start();
        }
        let p = if let Some(t) = rest.strip_prefix("at") {
            let (xy, t) = pair(t)?;
            rest = t;
            self.point(xy)?.0
        } else {
            if !self.items.is_empty() && !opts.contains("of ") {
                return None;
            }
            (0., 0.)
        };
        let (text, t) = group(rest)?;
        if !t.trim().is_empty() {
            return None;
        }
        self.caption(opts, p, text, id)?;
        if let Some(label) = value(opts, "label") {
            let (pos, t) = label.split_once(':')?;
            let sides = pos.split_whitespace().collect::<Vec<_>>();
            if sides.is_empty()
                || sides
                    .iter()
                    .any(|p| !matches!(*p, "above" | "below" | "left" | "right"))
            {
                return None;
            }
            self.caption(&sides.join(","), p, t, None)?;
        }
        Some(())
    }
    fn path_label(&mut self, path: &str, opts: &str, at: Point, body: &str) -> Option<()> {
        // A bare colour on a path also colours its labels. Explicit node
        // colours take precedence and the following nodes start fresh.
        let previous = self.fg;
        self.fg = self.color(path);
        let result = self.caption(opts, at, body, None);
        self.fg = previous;
        result
    }

    fn path(&mut self, cmd: &str, opts: &str, rest: &str) -> Option<()> {
        let pen = value(opts, "draw")
            .and_then(|k| theme::color(self.source, k))
            .unwrap_or_else(|| self.color(opts));
        let fill = if cmd == "fill" {
            Some(pen)
        } else {
            value(opts, "fill").and_then(|k| theme::color(self.source, k))
        };
        let stroke = (cmd != "fill").then_some(pen);
        let start = rest.trim_start();
        let direct = start.strip_prefix("plot");
        let (mut a, n, mut tail) = if direct.is_some() {
            ((0., 0.), None, start)
        } else {
            let (from, t) = pair(rest)?;
            let (p, n) = self.point(from)?;
            (p, n, t.trim_start())
        };
        if tail.starts_with("..") && fill.is_none() {
            if let Some((curve, label, "")) = self.segment(a, tail) {
                for p in curve.0 {
                    self.bounds(p);
                }
                if let Some((keys, body)) = label {
                    self.path_label(opts, keys, curve.at(0.5), body)?;
                }
                if cmd != "path" {
                    let arrow = opts.contains("->")
                        || opts.contains("-{Stealth")
                        || opts.contains("-{Latex");
                    self.add(
                        Shape::Cubic(curve, arrow, opts.contains("<->")),
                        stroke,
                        None,
                        opts,
                    );
                }
                return Some(());
            }
        }
        if direct.is_some() || tail.starts_with("..") || tail.starts_with("--plot") {
            let (mut path, mut tail) = if tail.starts_with("..") {
                self.curve(a, tail)?
            } else {
                let (mut path, t) =
                    self.plot(opts, tail.trim_start_matches("--").strip_prefix("plot")?)?;
                if direct.is_none() {
                    path.insert(0, a);
                }
                (path, t)
            };
            let mut closed = false;
            while let Some(next) = tail.strip_prefix("--") {
                if next.trim() == "cycle" {
                    closed = true;
                    tail = "";
                    break;
                }
                let (target, t) = pair(next)?;
                path.push(self.point(target)?.0);
                tail = t.trim_start();
                if path.len() > 160 {
                    return None;
                }
            }
            if !tail.is_empty() || fill.is_some() && !closed {
                return None;
            }
            for p in &path {
                self.bounds(*p)
            }
            self.add(Shape::Path(path, closed), stroke, fill, opts);
            return Some(());
        }
        let mut label_pos = a;
        let mut label = None;
        if let Some(t) = tail.strip_prefix("ellipse") {
            let (r, t) = pair(t)?;
            let (x, y) = r.split_once(" and ")?;
            let (rx, ry) = (length(x)? * self.unit.0, length(y)? * self.unit.1);
            self.bounds(offset(a, (-rx, -ry)));
            self.bounds(offset(a, (rx, ry)));
            self.add(Shape::Ellipse(a, rx.abs(), ry.abs()), stroke, fill, opts);
            tail = t.trim_start();
        } else if let Some(t) = tail.strip_prefix("circle") {
            let (r, t) = if let Some((o, t)) = option(t) {
                (value(o, "radius")?, t)
            } else {
                pair(t)?
            };
            let r = length(r)?;
            if r <= 0. {
                return None;
            }
            self.bounds(offset(a, (-r, -r)));
            self.bounds(offset(a, (r, r)));
            self.add(Shape::Circle(a, r), stroke, fill, opts);
            tail = t.trim_start();
        } else if let Some(t) = tail.strip_prefix("rectangle") {
            let rel = t.trim_start().strip_prefix("++");
            let (xy, t) = pair(rel.unwrap_or(t))?;
            let b = if rel.is_some() {
                offset(a, self.position(xy)?)
            } else {
                self.point(xy)?.0
            };
            self.bounds(a);
            self.bounds(b);
            self.add(Shape::Rect(a, b), stroke, fill, opts);
            tail = t.trim_start();
        } else {
            let arrow = opts.contains("->")
                || opts.contains("-{Stealth")
                || opts.contains("-{Latex")
                || opts.contains("<->");
            let both = opts.contains("<->");
            if tail.starts_with("-|") || tail.starts_with("|-") {
                let (target, t) = pair(&tail[2..])?;
                let b = self.point(target)?.0;
                let mid = if tail.starts_with("-|") {
                    (b.0, a.1)
                } else {
                    (a.0, b.1)
                };
                let (p, q) = if let Some(last) = t.trim_start().strip_prefix("--") {
                    let (v, end) = pair(last)?;
                    if !end.trim().is_empty() {
                        return None;
                    }
                    self.add(Shape::Path(vec![a, mid, b], false), stroke, None, opts);
                    (b, self.point(v)?.0)
                } else if t.trim().is_empty() {
                    self.add(Shape::Line(a, mid, false, false), stroke, None, opts);
                    (mid, b)
                } else {
                    return None;
                };
                for point in [a, mid, p, q] {
                    self.bounds(point)
                }
                self.add(Shape::Line(p, q, arrow, false), stroke, None, opts);
                return Some(());
            }
            let (to_options, mut t) = if let Some(t) = tail.strip_prefix("to") {
                let t = t.trim_start();
                let (keys, rest) = option(t).unwrap_or(("", t));
                (Some(keys), rest)
            } else {
                (None, tail.strip_prefix("--")?)
            };
            if let Some(rest) = t.trim_start().strip_prefix("node") {
                let (o, rest) = option(rest).unwrap_or(("", rest));
                let (body, rest) = group(rest)?;
                label = Some((o, body));
                t = rest;
            }
            let step = t.trim_start().starts_with("++");
            let (to, t) = pair(t.trim_start().trim_start_matches("++"))?;
            let (mut b, node) = if step {
                (self.position(to)?, None)
            } else {
                self.point(to)?
            };
            if let Some(node) = node {
                b = node.towards(a);
            }
            if let Some(n) = n {
                a = n.towards(b);
            }
            if step {
                b = offset(a, b);
            }
            self.bounds(a);
            self.bounds(b);
            tail = t.trim_start();
            label_pos = mean(a, b);
            let route = match to_options {
                Some(keys) => bend::route(a, b, opts, keys)?,
                None => Route::Straight,
            };
            if tail.starts_with("--") {
                let mut points = vec![a, b];
                let mut closed = false;
                while let Some(next) = tail.strip_prefix("--") {
                    let mut next = next.trim_start();
                    let mut text = None;
                    if let Some(t) = next.strip_prefix("node") {
                        let (style, t) = option(t).unwrap_or(("", t));
                        let (title, t) = group(t)?;
                        text = Some((style, title));
                        next = t.trim_start();
                    }
                    if let Some(t) = next.strip_prefix("cycle") {
                        if let Some((o, v)) = text {
                            self.path_label(opts, o, mean(*points.last()?, a), v)?;
                        }
                        closed = true;
                        tail = t;
                        break;
                    }
                    let (v, t) = pair(next)?;
                    let p = self.point(v)?.0;
                    if let Some((o, v)) = text {
                        self.path_label(opts, o, mean(*points.last()?, p), v)?;
                    }
                    self.bounds(p);
                    points.push(p);
                    tail = t.trim_start();
                    if points.len() > 96 {
                        return None;
                    }
                }
                if arrow && !closed && !both && fill.is_none() {
                    let end = points.pop()?;
                    let from = *points.last()?;
                    self.add(Shape::Path(points, false), stroke, None, opts);
                    self.add(Shape::Line(from, end, true, false), stroke, None, opts);
                } else {
                    if arrow || (fill.is_some() && !closed) {
                        return None;
                    }
                    self.add(Shape::Path(points, closed), stroke, fill, opts);
                }
            } else if let Some(t) = tail.strip_prefix("-|").or_else(|| tail.strip_prefix("|-")) {
                let (to, t) = pair(t)?;
                let (end, _) = self.point(to)?;
                let mid = if tail.starts_with("|-") {
                    (b.0, end.1)
                } else {
                    (end.0, b.1)
                };
                self.bounds(mid);
                self.bounds(end);
                self.add(Shape::Path(vec![a, b, mid], false), stroke, None, opts);
                self.add(Shape::Line(mid, end, arrow, false), stroke, None, opts);
                tail = t;
            } else if let Route::Curve(curve) = route {
                if fill.is_some() {
                    return None;
                }
                label_pos = curve.at(0.5);
                for point in curve.0 {
                    self.bounds(point);
                }
                if cmd != "path" {
                    self.add(Shape::Cubic(curve, arrow, both), stroke, None, opts);
                }
            } else {
                if fill.is_some() {
                    return None;
                }
                if cmd != "path" {
                    self.add(Shape::Line(a, b, arrow, both), stroke, None, opts);
                } else if label.is_none() {
                    return None;
                }
                if !tail.contains("midway") && label.is_none() {
                    label_pos = b;
                }
            }
        }
        if let Some(t) = tail.trim_start().strip_prefix("node") {
            let (o, t) = option(t).unwrap_or(("", t));
            let (body, t) = group(t)?;
            if let Some((o, v)) = label.take() {
                self.path_label(opts, o, label_pos, v)?;
            }
            label = Some((o, body));
            tail = t;
            while let Some(t) = tail.trim_start().strip_prefix("node") {
                if self.items.len() >= 120 {
                    return None;
                }
                if let Some((o, v)) = label.take() {
                    self.path_label(opts, o, label_pos, v)?;
                }
                let (o, t) = option(t).unwrap_or(("", t));
                let (v, t) = group(t)?;
                label = Some((o, v));
                tail = t;
            }
        }
        if !tail.trim().is_empty() {
            if tail.trim_start().starts_with('(')
                && tail.len() < rest.len()
                && self.items.len() < 120
            {
                if let Some((o, body)) = label {
                    self.path_label(opts, o, label_pos, body)?;
                }
                return self.path(cmd, opts, tail);
            }
            return None;
        }
        if let Some((o, body)) = label {
            self.path_label(opts, o, label_pos, body)?;
        }
        Some(())
    }
    fn pt(&self, p: Point) -> String {
        format!(
            "pt({:.0},{:.0})",
            self.inset + (p.0 - self.x0) * self.scale,
            self.inset + (self.y1 - p.1) * self.scale
        )
    }
    fn tip(&self, p: Point, q: Point, ink: &str, code: &mut String) {
        let dx = q.0 - p.0;
        let dy = q.1 - p.1;
        let len = dx.hypot(dy);
        if len < 0.01 {
            return;
        }
        // Keep both wings inside the drawing padding even at maximum zoom.
        let k = (0.16 / len).min(0.43).min(400. / (self.scale * len));
        let l = offset(q, ((-dx - 0.43 * dy) * k, (-dy + 0.43 * dx) * k));
        let r = offset(q, ((-dx + 0.43 * dy) * k, (-dy - 0.43 * dx) * k));
        let _ = writeln!(
            code,
            "    fill({ink},polygon([{},{},{}]))",
            self.pt(q),
            self.pt(l),
            self.pt(r)
        );
    }
    fn emit(mut self, w: f64, h: f64) -> Option<String> {
        let sx = self.x1 - self.x0;
        let sy = self.y1 - self.y0;
        // In a minipage maintain physical centimetres. Only scale
        // down if the path would cross the available measure. The
        // displayed drawing uses 1/100 TeX point per coordinate.
        let (w, h, limit) = if let Some(col) = self.column {
            self.inset = self
                .items
                .iter()
                .filter(|s| s.stroke.is_some())
                .map(|s| s.pen)
                .max()
                .unwrap_or(0) as f64
                / 2.
                + 1.;
            (
                col.width * 100. * 72.27 / 72. - 1.,
                col.height,
                7227. / 2.54,
            )
        } else {
            (w, h, 3400.)
        };
        let edge = 2. * self.inset;
        self.scale = ((w - edge) / sx).min((h - edge) / sy).min(limit);
        if self.scale < 820. || !self.scale.is_finite() {
            return None;
        }
        let mut code = format!(
            "\\fit(10){{\n\n\\drawing({:.0},{:.0},{{\n",
            edge + sx * self.scale,
            edge + sy * self.scale
        );
        let start = code.len();
        for item in &self.items {
            // Separate TikZ nodes can touch. Endpoints which coincide at
            // the output precision yield no stroke and no arrow head.
            let invisible = match &item.shape {
                Shape::Rect(a, b) | Shape::Rounded(a, b, _) | Shape::Line(a, b, ..) => {
                    self.pt(*a) == self.pt(*b)
                }
                Shape::Cubic(Cubic(points), ..) => {
                    points.windows(2).all(|ab| self.pt(ab[0]) == self.pt(ab[1]))
                }
                Shape::Ellipse(_, rx, ry) => (rx.min(*ry) * self.scale).round() < 1.,
                Shape::Path(points, _) => {
                    !points.windows(2).any(|ab| self.pt(ab[0]) != self.pt(ab[1]))
                }
                Shape::Circle(_, radius) => (radius * self.scale).round() < 1.,
                Shape::Caption(..) => false,
            };
            if invisible {
                continue;
            }
            let col = ink(item.stroke.unwrap_or(self.fg));
            let mut tips = None;
            let shape = match &item.shape {
                Shape::Rect(a, b) => format!("rect({},{})", self.pt(*a), self.pt(*b)),
                Shape::Circle(a, r) => format!("circle({},{:.0})", self.pt(*a), r * self.scale),
                Shape::Ellipse(a, rx, ry) => format!(
                    "ellipse({},{:.0},{:.0})",
                    self.pt(*a),
                    rx * self.scale,
                    ry * self.scale
                ),
                Shape::Rounded(a, b, radius) => format!(
                    "rounded_rect({},{},{:.0})",
                    self.pt(*a),
                    self.pt(*b),
                    radius * self.scale
                ),
                Shape::Cubic(Cubic([a, u, v, b]), arrow, both) => {
                    if *arrow {
                        tips = Some((*v, *b, *u, *a, *both));
                    }
                    format!(
                        "bezier({},{},{},{})",
                        self.pt(*a),
                        self.pt(*u),
                        self.pt(*v),
                        self.pt(*b)
                    )
                }
                Shape::Path(points, closed) => {
                    let points = points
                        .iter()
                        .map(|p| self.pt(*p))
                        .collect::<Vec<_>>()
                        .join(",");
                    format!(
                        "{}([{points}])",
                        if *closed { "polygon" } else { "polyline" }
                    )
                }
                Shape::Line(a, b, arrow, both) => {
                    if *arrow {
                        tips = Some((*a, *b, *b, *a, *both));
                    }
                    format!("line({},{})", self.pt(*a), self.pt(*b))
                }
                Shape::Caption(p, label) => {
                    label.emit(&self, *p, &col, &mut code);
                    continue;
                }
            };
            if item.stroke.is_some() {
                let fill = item
                    .fill
                    .map_or(String::new(), |v| format!("fill=just {},", ink(v)));
                let dash = if item.dash { "dash=230,gap=140," } else { "" };
                let _ = writeln!(
                    code,
                    "    paint(pen(width={},{dash}{fill}{col}),{shape})",
                    item.pen
                );
            } else {
                let _ = writeln!(code, "    fill({},{shape})", ink(item.fill?));
            }
            if let Some((u, b, v, a, both)) = tips {
                self.tip(u, b, &col, &mut code);
                if both {
                    self.tip(v, a, &col, &mut code);
                }
            }
        }
        if code.len() == start {
            return None;
        }
        code.push_str("})\n\n}");
        (code.len() < 32768).then_some(code)
    }
}

/// The picture's node style supplies the default. A size command
/// local to a label still takes precedence in Label::parse.
pub(super) fn node_size(text: &str) -> Option<&str> {
    let (opts, _) = option(text.strip_prefix(r"\begin{tikzpicture}")?)?;
    let (style, _) = group(nodes::get(opts, "every node/.style")?)?;
    let font = nodes::get(style, "font")?;
    font.match_indices('\\')
        .rev()
        .filter_map(|(i, _)| command(&font[i..]).map(|p| p.0))
        .find(|name| super::slide_spacing::SIZE_NAMES.contains(name))
}

#[derive(Clone, Copy)]
pub(super) struct FramePictures {
    pub height: f64,
    pub below_columns: bool,
    pub count: u32,
}

// Two columns share one strip of the frame. Count their text, not the
// environment names, column widths or font declarations as additional
// rows. Keep the contents of groups, including titles and bold labels.
fn prose_length(mut text: &str) -> usize {
    let mut count = 0;
    while let Some(c) = text.chars().next() {
        if let Some((name, rest)) = command(text) {
            text = rest;
            if matches!(name, "begin" | "end" | "column") {
                text = group(rest).map_or(rest, |(_, tail)| tail);
            }
        } else {
            count += usize::from(!c.is_whitespace() && !matches!(c, '{' | '}' | '$'));
            text = &text[c.len_utf8()..];
        }
    }
    count
}

// Count all the text on this frame, including captions after a diagram.
// Space is shared by diagrams stacked in the same flow.
pub(super) fn frame_pictures(mut s: &str) -> Option<FramePictures> {
    let mut count = 0;
    let mut prose = 0;
    let mut below_columns = false;
    while let Some((prefix, t)) = s.split_once(r"\begin{tikzpicture}") {
        let (picture, tail) = t.split_once(r"\end{tikzpicture}")?;
        s = tail;
        below_columns = count == 0
            && !s.contains(r"\begin{tikzpicture}")
            && !picture.contains("overlay")
            && prefix
                .rsplit_once(r"\end{columns}")
                .is_some_and(|(_, after)| {
                    matches!(after.trim(), "" | r"\begin{center}" | r"\centering")
                });
        prose += if below_columns {
            prose_length(prefix)
        } else {
            prefix.chars().count()
        };
        count += 1;
    }
    if count == 0 {
        return None;
    }
    prose += s.chars().count();
    let available = if prose > 420 {
        4300.
    } else if prose > 280 {
        4900.
    } else if prose > 160 {
        7100.
    } else {
        11500.
    };
    Some(FramePictures {
        height: (available / f64::from(count)).max(3650.0),
        below_columns,
        count,
    })
}
pub(super) fn drawing(
    text: &str,
    preamble: &str,
    fg: Color,
    context: &str,
    slides: bool,
    max_height: Option<f64>,
    column: Option<Column>,
) -> Option<String> {
    let raw = text
        .strip_prefix(r"\begin{tikzpicture}")?
        .strip_suffix(r"\end{tikzpicture}")?;
    if raw.len() > 12000 {
        return None;
    }
    let (spec, body) = option(raw).unwrap_or(("", raw));
    let page = slides
        && has(spec, "overlay")
        && has(spec, "remember picture")
        && body.contains("current page.");
    if !page && (raw.contains("overlay") || raw.contains("remember picture")) {
        return None;
    }
    let clean = super::strip_comments(body);
    let body = clean.as_str();
    let body = loops::expand(body)?;
    let mut scene = Scene {
        source: preamble,
        fg,
        nodes: BTreeMap::new(),
        items: Vec::new(),
        x0: f64::INFINITY,
        y0: f64::INFINITY,
        x1: f64::NEG_INFINITY,
        y1: f64::NEG_INFINITY,
        scale: 1.,
        column,
        inset: 210.,
        node_font: (!slides && spec.contains("every node/.style")).then(|| {
            let size = if spec.contains(r"\scriptsize") {
                7.
            } else if spec.contains(r"\footnotesize") {
                8.
            } else if spec.contains(r"\small") {
                if preamble.contains("12pt") {
                    10.
                } else {
                    9.
                }
            } else {
                10.
            };
            size * 2.54 / 72.27
        }),
        origin: (0., 0.),
        unit: (
            value(spec, "x").and_then(length).unwrap_or(1.),
            value(spec, "y").and_then(length).unwrap_or(1.),
        ),
    };
    let screen = page.then(|| super::paper::Screen::read(preamble));
    if let Some(sheet) = screen {
        let rx = sheet.width * 2.54 / 144.;
        let ry = sheet.height * 2.54 / 144.;
        scene.nodes.insert(
            "current page".into(),
            Node {
                p: (rx, -ry),
                rx,
                ry,
            },
        );
    }
    let body = body.replace(r"\end{scope}", r"\end{scope};");
    let mut scopes = Vec::new();
    for mut step in loops::fields(&body, ';')?
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        while let Some(t) = step.strip_prefix(r"\begin{scope}") {
            if scopes.len() >= 8 {
                return None;
            }
            scopes.push((scene.origin, scene.unit));
            let (spec, tail) = option(t).unwrap_or(("", t));
            for field in loops::fields(spec, ',')? {
                if field.is_empty() {
                    continue;
                }
                let (name, v) = field.split_once('=')?;
                match name.trim() {
                    "shift" => {
                        let (xy, rest) = pair(group(v)?.0)?;
                        if !rest.is_empty() {
                            return None;
                        }
                        scene.origin = scene.point(xy)?.0;
                    }
                    "xshift" => scene.origin.0 += length(v)?,
                    "yshift" => scene.origin.1 += length(v)?,
                    "x" => scene.unit.0 = length(v)?,
                    "y" => scene.unit.1 = length(v)?,
                    _ => return None,
                }
            }
            step = tail.trim_start();
        }
        if step == r"\end{scope}" {
            (scene.origin, scene.unit) = scopes.pop()?;
            continue;
        }
        if scene.items.len() >= 120 {
            return None;
        }
        let (cmd, tail) = command(step)?;
        let (opts, rest) = option(tail).unwrap_or(("", tail));
        let expanded = styles(opts, spec, preamble)?;
        let opts = expanded.as_str();
        match cmd {
            "coordinate" => {
                let (name, t) = pair(rest)?;
                let (xy, tail) = pair(t.trim_start().strip_prefix("at")?)?;
                let p = scene.point(xy)?.0;
                if !tail.trim().is_empty()
                    || scene
                        .nodes
                        .insert(name.into(), Node { p, rx: 0., ry: 0. })
                        .is_some()
                {
                    return None;
                }
            }
            "node" => scene.node(opts, rest.trim_start())?,
            "draw" | "fill" | "filldraw" | "path" if cmd != "path" || rest.contains("node") => {
                scene.path(cmd, opts, rest)?
            }
            _ => return None,
        }
    }
    // A single rule, rectangle or label is a complete picture. emit()
    // still rejects a path that collapses to an invisible mark.
    if !scopes.is_empty() || scene.items.is_empty() {
        return None;
    }
    if let Some(sheet) = screen {
        let w = sheet.width.floor() as usize;
        let h = sheet.height.floor() as usize;
        if let Some(code) = scene.backdrop(w, h) {
            return Some(code);
        }
        // Keep the centimetre coordinate system used by TikZ. The 2.1 bp
        // drawing safety inset is internal to the paper for overlays.
        let scale = 7200. / 2.54;
        let dx = 210. / scale;
        let x = ((w - 1) as f64 * 100. - 210.) / scale;
        let y = ((h - 1) as f64 * 100. - 210.) / scale;
        if scene.x0 < dx || scene.y1 > -dx || scene.x1 > x || scene.y0 < -y {
            scene.bounds((0., 0.));
            scene.bounds((sheet.width * 2.54 / 72., -sheet.height * 2.54 / 72.));
        } else {
            scene.x0 = dx;
            scene.y1 = -dx;
            scene.x1 = x;
            scene.y0 = -y;
        }
        let drawing = scene.emit((w - 1) as f64 * 100., (h - 1) as f64 * 100.)?;
        return Some(format!(
            "\\place(x=0,y=0,width={w},height={h},wrap=false){{\n\n{drawing}\n\n}}"
        ));
    }
    let frame = context.rsplit_once(r"\begin{frame}").map_or("", |p| p.1);
    let col = frame
        .rsplit_once(r"\begin{columns}")
        .filter(|p| !p.1.contains(r"\end{columns}"))
        .and_then(|p| p.1.rsplit_once(r"\column{"))
        .and_then(|p| p.1.split_once(r"\textwidth}"))
        .and_then(|p| num(p.0));
    let (width, height) = if !slides && preamble.contains(r"\newcommand{\parthead}") {
        let natural = |cm: f64| 420. + cm * 7200. / 2.54;
        (
            natural(scene.x1 - scene.x0).min(47400.),
            natural(scene.y1 - scene.y0).min(14400.),
        )
    } else if !slides {
        (39200., 11900.)
    } else if let Some(c) = col.filter(|_| preamble.contains("talkstyle}")) {
        let natural = |cm: f64| 420. + cm * 7200. / 2.54;
        (
            natural(scene.x1 - scene.x0).min(c * 44787.4),
            natural(scene.y1 - scene.y0).min(14500.),
        )
    } else if let Some(c) = col {
        ((c * 40000. - 700.).clamp(7100., 32000.), 14500.)
    } else if frame.len() > 400 {
        (35300., 5100.)
    } else {
        (39500., 11300.)
    };
    let height = if slides && col.is_some() && preamble.contains(r"\rule{\linewidth}") {
        height.min(13100.)
    } else if slides && (col.is_none() || preamble.contains("talkstyle}")) {
        max_height.map_or(height, |h| h.min(height))
    } else {
        height
    };
    scene.emit(width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_picture_below_columns_uses_the_full_measure_and_inherits_the_node_size() {
        let pic = r"\begin{tikzpicture}[every node/.style = {align=center, font={\bfseries\footnotesize}}]
            \node[draw] (a) {Left};
            \node[draw, right=3cm of a, font=\scriptsize] (b) {Right};
            \draw (a) -- (b);
        \end{tikzpicture}";
        let cols = format!(
            r"\begin{{columns}}[T]\column{{.46\textwidth}}{}\column{{.46\textwidth}}{}\end{{columns}}",
            r"\textbf{A} ".repeat(23),
            r"\textbf{B} ".repeat(23)
        );
        let together = format!("{cols}\\begin{{center}}\n{pic}\n\\end{{center}}");
        let frame = frame_pictures(&together).unwrap();
        assert!(frame.below_columns);
        assert_eq!(frame.height, 11500.);
        assert!(
            !frame_pictures(&format!("{pic}{cols}"))
                .unwrap()
                .below_columns
        );
        assert!(
            !frame_pictures(&format!("{together}{pic}"))
                .unwrap()
                .below_columns
        );
        assert_eq!(node_size(pic), Some("footnotesize"));
        assert_eq!(node_size(&pic.replace("footnotesize", "smallcaps")), None);
        let area = Column {
            width: 395.,
            height: frame.height,
            class: 10,
            em: 8.,
            ja_scale: 1.,
        };
        let code = drawing(pic, "", [0; 3], &cols, true, Some(frame.height), Some(area)).unwrap();
        assert!(
            code.contains("size=800,") && code.contains("size=700,"),
            "{code}"
        );
    }

    #[test]
    fn coincident_endpoints_cannot_invalidate_other_marks() {
        let pic = r"\begin{tikzpicture}
          \draw[->] (1,0) -- (1.000001,0);
          \draw (2,1) -- (2,1) -- (2,1);
          \draw (0,0) -- (2,1);
        \end{tikzpicture}";
        let code = drawing(pic, "", [0; 3], "", false, None, None).unwrap();
        assert_eq!(code.matches("paint(").count(), 1, "{code}");
        assert!(code.contains("line("));
    }

    #[test]
    fn native_curves_keep_both_tips_and_the_edge_label_above_or_below_the_chord() {
        let pic = r"\begin{tikzpicture}
            \draw[<->,red] (6,0) to[bend left=25] node[below]{return} (0,0);
            \draw (0,0) to (6,0);
            \draw[blue] (2,1) ellipse (1 and .4);
            \node at (3,1) {title};
        \end{tikzpicture}";
        let code = drawing(pic, "", [0; 3], "", true, None, None).unwrap();
        assert_eq!(code.matches("bezier(").count(), 1, "{code}");
        assert_eq!(code.matches("line(").count(), 1, "{code}");
        assert_eq!(code.matches("polygon(").count(), 2, "{code}");
        assert!(code.contains("ellipse("), "{code}");
        let label = |word: &str| code.lines().find(|s| s.contains(word)).unwrap();
        assert!(label("return").contains("ink(255,0,0)"), "{code}");
        assert!(label("title").contains("ink(0,0,0)"), "{code}");
        let y = |line: &str| {
            line.split_once("pt(")
                .unwrap()
                .1
                .split_once(',')
                .unwrap()
                .1
                .split_once(')')
                .unwrap()
                .0
                .parse::<i32>()
                .unwrap()
        };
        assert!(y(label("return")) > y(label("bezier(")), "{code}");
    }

    #[test]
    fn tikz_pens_keep_physical_widths_and_tints() {
        let pic = r"\begin{tikzpicture}
            \fill[red,opacity=.5,rounded corners=2pt] (0,0) rectangle (1,1);
            \draw[blue,line width=2pt] (0,0) -- (2,1);
            \draw[very thick] (0,1) -- (1,0);
            \end{tikzpicture}";
        let code = drawing(pic, "", [0; 3], "", false, None, None).unwrap();
        for part in [
            "pen(width=199,",
            "pen(width=120,",
            "fill(ink(255,128,128),rounded_rect(",
        ] {
            assert!(code.contains(part), "{code}");
        }
    }

    #[test]
    fn transformed_paths_and_samples_keep_their_labels() {
        let pic = r"\begin{tikzpicture}
        \begin{scope}[shift={(2,.5)},x=2cm]
        \foreach \i in {0,1}\fill (\i,.5) circle (2pt) node[below=1mm] {$\i$};
        \draw[domain=0:1] plot (\x,{exp(-\x)});
        \end{scope}
        \fill (1,0)..controls(1,2)and(2,1)..(3,0)--cycle;
        \end{tikzpicture}";
        let code = drawing(pic, "", [0; 3], "", false, None, None).unwrap();
        assert_eq!(code.matches("circle(").count(), 2);
        assert_eq!(code.matches("text_at(").count(), 2);
        assert!(code.contains("polyline(") && code.contains("polygon("));
        for bad in [
            pic.replace("exp", "external"),
            pic.replace(r"\end{scope}", ""),
            pic.replace("(2pt)", "(bad)"),
        ] {
            assert!(drawing(&bad, "", [0; 3], "", false, None, None).is_none());
        }
    }

    #[test]
    fn single_run_labels_keep_their_anchor_when_the_text_changes() {
        let pic = r"\begin{tikzpicture}
        \draw (0,0) rectangle (8,4);
        \node at (4,2) {short};
        \end{tikzpicture}";
        let render = |input: &str| drawing(input, "", [0; 3], "", false, None, None).unwrap();
        for (option, expected) in [
            ("", "text_at(size="),
            ("anchor=west", r#"text_at(align="start","#),
            ("anchor=east", r#"text_at(align="end","#),
            ("right", r#"text_at(align="start","#),
            ("left", r#"text_at(align="end","#),
        ] {
            let node = if option.is_empty() {
                r"\node".to_owned()
            } else {
                format!(r"\node[{option}]")
            };
            let source = pic.replace(r"\node", &node);
            let before = render(&source);
            let after = render(&source.replace("short", "longer text"));
            assert!(before.contains(expected), "{option}: {before}");
            assert_eq!(before.replace("short", "longer text"), after, "{option}");
        }
    }

    #[test]
    fn editable_labels_and_bounded_loops() {
        let preamble = r"\newcommand{\Family}[1]{\Gamma_{#1}}";
        let pic = r"\begin{tikzpicture}
        \foreach \x in {1,...,3} {\draw (\x,0) -- (\x,1);}
        \node[anchor=west] at (0,2) {$\Family{s}$};
        \end{tikzpicture}";
        let code = drawing(pic, preamble, [0; 3], "", true, None, None).unwrap();
        assert!(code.contains("Γ") && code.contains("text_at"));
        assert_eq!(code.matches("paint(").count(), 3);
        for bad in [
            pic.replace("...,3", "...,128"),
            pic.replace("\\Family{s}", "\\unhandled"),
            pic.replace("\\end{tikzpicture}", r"\path (0,3);\end{tikzpicture}"),
        ] {
            assert!(drawing(&bad, preamble, [0; 3], "", true, None, None).is_none());
        }
    }
}
