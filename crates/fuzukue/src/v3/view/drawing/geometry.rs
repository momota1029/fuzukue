//! Geometry in the same units as std::mark::drawing (1000 per em, y down).
//! The board and the source writer use the same paths, including arrowheads.
use super::through;
use kurbo::Shape;
use std::ops::{Add, Sub};

pub(super) const LABEL_SIZE: i32 = 1000;
pub(super) const GRID: i32 = 500;
pub(super) const LIMIT: usize = 256;
pub(super) const MAX_VERTICES: usize = 512;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Pt(pub i32, pub i32);

impl Add for Pt {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0, self.1 + other.1)
    }
}

impl Sub for Pt {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self(self.0 - other.0, self.1 - other.1)
    }
}

impl Pt {
    pub fn distance(self, other: Self) -> f32 {
        let Pt(x, y) = self - other;
        (x as f32).hypot(y as f32)
    }

    pub fn snap(self, grid: i32) -> Self {
        let round = |v| (v as f32 / grid as f32).round() as i32 * grid;
        Self(round(self.0), round(self.1))
    }

    fn min(self, p: Self) -> Self {
        Self(self.0.min(p.0), self.1.min(p.1))
    }

    fn max(self, p: Self) -> Self {
        Self(self.0.max(p.0), self.1.max(p.1))
    }

    pub fn contains(self, p: Self) -> bool {
        p.0 >= 0 && p.1 >= 0 && p.0 <= self.0 && p.1 <= self.1
    }
}

/// Include the actual extrema between knots and the stroke on both sides.
/// The browser preview and the board must agree at the page boundary.
pub(super) fn stroke_bounds(path: &kurbo::BezPath, width: i32) -> (Pt, Pt) {
    let bounds = path.bounding_box();
    let r = width as f64 / 2.;
    (
        Pt(
            (bounds.x0 - r).floor() as i32,
            (bounds.y0 - r).floor() as i32,
        ),
        Pt((bounds.x1 + r).ceil() as i32, (bounds.y1 + r).ceil() as i32),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    Select,
    Rect,
    Oval,
    Line,
    Arrow,
    Curve,
    Polygon,
    Graph,
    Through { closed: bool, tension: u8 },
    Pen,
    Text,
}

impl Tool {
    pub const THROUGH: Self = Self::Through {
        closed: false,
        tension: 0,
    };

    pub fn closed(self) -> bool {
        matches!(
            self,
            Self::Rect | Self::Oval | Self::Polygon | Self::Through { closed: true, .. }
        )
    }

    pub fn through(self) -> bool {
        matches!(self, Self::Through { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Style {
    pub color: u32,
    pub width: i32,
    pub fill: Option<u32>,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            color: 0x126759,
            width: 80,
            fill: None,
        }
    }
}

pub(super) fn wash(color: u32) -> u32 {
    let light = |n: u32| 220 + ((color >> n) & 255) * 35 / 255;
    light(16) << 16 | light(8) << 8 | light(0)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Object {
    pub tool: Tool,
    pub points: Vec<Pt>,
    // Sorted unique indices in the collapsed through-point list.
    pub sharp: Vec<usize>,
    pub style: Style,
    pub text: String,
    pub graph: Option<Box<super::graph::Graph>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Drawing {
    pub size: Pt,
    pub objects: Vec<Object>,
}

fn distance_to_segment(p: Pt, a: Pt, b: Pt) -> f32 {
    let Pt(dx, dy) = b - a;
    let Pt(x, y) = p - a;
    let (dx, dy) = (dx as f32, dy as f32);
    let (x, y) = (x as f32, y as f32);
    let q = ((x * dx + y * dy) / (dx * dx + dy * dy).max(1.)).clamp(0., 1.);
    (x - q * dx).hypot(y - q * dy)
}

impl Object {
    pub fn new(tool: Tool, p: Pt, mut style: Style, text: String) -> Self {
        if !tool.closed() {
            style.fill = None;
        }
        if tool == Tool::Text {
            style.width = LABEL_SIZE;
        }
        Self {
            tool,
            style,
            points: match tool {
                Tool::Pen | Tool::Text | Tool::Polygon | Tool::Through { .. } => vec![p],
                Tool::Curve => vec![p; 3],
                _ => vec![p, p],
            },
            text,
            graph: None,
            sharp: vec![],
        }
    }

    pub fn closed(&self) -> bool {
        self.tool.closed()
    }

    pub fn handles(&self) -> &[Pt] {
        match self.tool {
            Tool::Text => &[],
            Tool::Pen if self.points.len() > 32 => &[],
            _ => &self.points,
        }
    }

    pub fn reshape(&mut self, i: usize, p: Pt, shift: bool) {
        if matches!(
            self.tool,
            Tool::Polygon | Tool::Curve | Tool::Pen | Tool::Through { .. }
        ) {
            self.points[i] = p;
            return;
        }
        let a = self.points[1 - i];
        let Pt(dx, dy) = p - a;
        let mut next = p;
        if self.tool == Tool::Graph {
            if shift {
                // Project the pointer onto the original diagonal, keeping
                // the aspect ratio and the opposite corner fixed.
                let Pt(w, h) = self.points[i] - a;
                let (w, h) = (w as f64, h as f64);
                let scale = ((dx as f64 * w + dy as f64 * h) / (w * w + h * h).max(1.)).max(0.);
                next = a + Pt((w * scale).round() as i32, (h * scale).round() as i32);
            }
            self.points[0] = a.min(next);
            self.points[1] = a.max(next);
            return;
        }
        if shift {
            if self.closed() {
                let n = dx.abs().max(dy.abs());
                next = a + Pt(if dx < 0 { -n } else { n }, if dy < 0 { -n } else { n });
            } else if dx.abs() > 2 * dy.abs() {
                next.1 = a.1;
            } else if dy.abs() > 2 * dx.abs() {
                next.0 = a.0;
            } else {
                let n = dx.abs().max(dy.abs());
                next = a + Pt(dx.signum() * n, dy.signum() * n);
            }
        }
        if self.tool == Tool::Oval {
            // Integer radii also preserve the same two handles on re-open.
            next = a + (next - a).snap(2);
        }
        self.points[i] = next;
    }

    pub fn bend(&mut self, end: Pt, size: Pt) {
        let start = self.points[0];
        let Pt(dx, dy) = end - start;
        let middle = start + Pt(dx / 2, dy / 2);
        let normal = Pt(dy / 3, -dx / 3);
        let pad = (self.style.width + 1) / 2;
        let low = Pt(pad, pad);
        let high = size - low;
        let clamp = |p: Pt| p.max(low).min(high);
        let a = clamp(middle + normal);
        let b = clamp(middle - normal);
        self.points[1] = if a.distance(middle) >= b.distance(middle) {
            a
        } else {
            b
        };
        self.points[2] = end;
    }

    // Repeated linear interpolation covers both quadratic and cubic paths.
    fn curve_point(&self, t: f32) -> Pt {
        let lerp = |a: Pt, b: Pt| {
            let Pt(dx, dy) = b - a;
            a + Pt(
                (dx as f32 * t).round() as i32,
                (dy as f32 * t).round() as i32,
            )
        };
        let points = &self.points;
        let a = lerp(points[0], points[1]);
        let b = lerp(points[1], points[2]);
        if points.len() == 3 {
            lerp(a, b)
        } else {
            lerp(lerp(a, b), lerp(b, lerp(points[2], points[3])))
        }
    }

    pub fn stroke_to(&mut self, p: Pt) {
        let n = self.points.len();
        if n >= MAX_VERTICES || p.distance(self.points[n - 1]) < 55. {
            return;
        }
        if n >= 2 && distance_to_segment(self.points[n - 1], self.points[n - 2], p) < 24. {
            self.points.pop();
        }
        self.points.push(p);
    }

    pub fn arrow(&self) -> [Pt; 5] {
        let (a, b) = (self.points[0], self.points[1]);
        let length = a.distance(b).max(1.);
        let Pt(x, y) = a - b;
        let k = (length * 0.36).min(580.) / length;
        let (x, y) = (x as f32 * k, y as f32 * k);
        let wing = |t: f32| b + Pt((x - y * t).round() as i32, (y + x * t).round() as i32);
        [a, b, wing(0.55), b, wing(-0.55)]
    }

    pub fn corners(&self) -> (Pt, Pt) {
        let (a, b) = (self.points[0], self.points[1]);
        (a.min(b), a.max(b))
    }

    pub fn bounds(&self) -> (Pt, Pt) {
        if self.tool == Tool::Graph {
            return self.corners();
        }
        if let Tool::Through { closed, tension } = self.tool {
            let path = through::path(&self.points, closed, tension, &self.sharp);
            if !path.is_empty() {
                return stroke_bounds(&path, self.style.width);
            }
        }
        if self.tool == Tool::Text {
            // Keep a full em per character available for Japanese glyphs.
            let n = self.style.width;
            let d = Pt(
                (self.text.chars().take(1025).count() as i32 * n + n / 2) / 2,
                n * 3 / 4,
            );
            return (self.points[0] - d, self.points[0] + d);
        }
        let arrow;
        let points = if self.tool == Tool::Arrow {
            arrow = self.arrow();
            &arrow[..]
        } else {
            &self.points[..]
        };
        let r = (self.style.width + 1) / 2;
        let low = points.iter().copied().reduce(Pt::min).unwrap();
        let high = points.iter().copied().reduce(Pt::max).unwrap();
        (low - Pt(r, r), high + Pt(r, r))
    }

    pub fn translate(&mut self, by: Pt, size: Pt) {
        let (lo, hi) = self.bounds();
        let shift = by.min(size - hi).max(Pt(0, 0) - lo);
        for point in &mut self.points {
            *point = *point + shift;
        }
    }

    pub fn valid(&self, size: Pt) -> bool {
        let (a, b) = self.bounds();
        if !size.contains(a) || !size.contains(b) {
            return false;
        }
        match self.tool {
            Tool::Select => false,
            Tool::Graph => {
                let Pt(w, h) = b - a;
                // Keep labels and stroke caps within the picture margin.
                w >= 1000
                    && h >= 500
                    && self.graph.as_ref().is_some_and(|g| {
                        g.limits.valid()
                            && !g.rows.is_empty()
                            && (0..g.rows.len())
                                .all(|i| g.style(i, self.style).width * 5 <= w.min(h))
                    })
            }
            Tool::Text => {
                self.text.len() <= 1024
                    && !self.text.trim().is_empty()
                    && !self.text.chars().any(char::is_control)
            }
            Tool::Rect | Tool::Oval => {
                self.points[0].0 != self.points[1].0 && self.points[0].1 != self.points[1].1
            }
            Tool::Through { closed, tension } => {
                tension <= 100
                    && self.sharp.iter().all(|&k| k < self.points.len())
                    && self.sharp.windows(2).all(|pair| pair[0] < pair[1])
                    && self.points.len() >= if closed { 3 } else { 2 }
                    && self.points.len() <= MAX_VERTICES
                    && !self.points.windows(2).any(|p| p[0] == p[1])
                    && (!closed || self.points.first() != self.points.last())
            }
            Tool::Polygon => self.points.windows(3).any(|triangle| {
                let Pt(ax, ay) = triangle[1] - triangle[0];
                let Pt(bx, by) = triangle[2] - triangle[0];
                ax as i64 * by as i64 != bx as i64 * ay as i64
            }),
            _ => self.points.windows(2).any(|p| p[0] != p[1]),
        }
    }

    pub fn insertion(&self, p: Pt, tolerance: f32) -> Option<(usize, Pt)> {
        let Tool::Through { closed, tension } = self.tool else {
            return None;
        };
        if self.points.len() >= MAX_VERTICES {
            return None;
        }
        let path = through::path(&self.points, closed, tension, &self.sharp);
        let radius = tolerance + self.style.width as f32 * 0.5;
        let (span, knot) = through::nearest(&path, p, radius)?;
        if self.points.iter().any(|pt| pt.distance(knot) < tolerance) {
            return None;
        }
        Some((span + 1, knot))
    }

    pub fn hit(&self, p: Pt, tolerance: f32) -> bool {
        let radius = tolerance + self.style.width as f32 * 0.5;
        match self.tool {
            Tool::Through { closed, tension } => {
                let path = through::path(&self.points, closed, tension, &self.sharp);
                through::nearest(&path, p, radius).is_some()
                    || (closed
                        && self.style.fill.is_some()
                        && path.contains(kurbo::Point::new(p.0 as f64, p.1 as f64)))
            }
            Tool::Oval => {
                let (a, b) = self.corners();
                let (w, h) = ((b.0 - a.0) as f32, (b.1 - a.1) as f32);
                let u = (2 * p.0 - a.0 - b.0) as f32 / w.max(1.);
                let v = (2 * p.1 - a.1 - b.1) as f32 / h.max(1.);
                u.hypot(v) <= 1. + 2. * radius / w.min(h).max(1.)
            }
            Tool::Rect | Tool::Text | Tool::Graph => {
                let (a, b) = self.bounds();
                let t = Pt(tolerance as i32, tolerance as i32);
                (b - a + t + t).contains(p - a + t)
            }
            Tool::Curve => {
                let mut last = self.points[0];
                (1..=32).any(|i| {
                    let next = self.curve_point(i as f32 / 32.);
                    let hit = distance_to_segment(p, last, next) <= radius;
                    last = next;
                    hit
                })
            }
            Tool::Polygon => {
                let mut inside = false;
                let mut a = *self.points.last().unwrap();
                for &b in &self.points {
                    if distance_to_segment(p, a, b) <= radius {
                        return true;
                    }
                    if (a.1 > p.1) != (b.1 > p.1) {
                        let fraction = (p.1 - a.1) as f32 / (b.1 - a.1) as f32;
                        if ((p.0 - a.0) as f32) < (b.0 - a.0) as f32 * fraction {
                            inside = !inside;
                        }
                    }
                    a = b;
                }
                inside
            }
            Tool::Arrow => self
                .arrow()
                .windows(2)
                .any(|pair| distance_to_segment(p, pair[0], pair[1]) <= radius),
            _ => self
                .points
                .windows(2)
                .any(|pair| distance_to_segment(p, pair[0], pair[1]) <= radius),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn constrain_resize_and_move_without_crossing_the_edge() {
        let mut object = Object::new(Tool::Oval, Pt(2200, 2200), Style::default(), String::new());
        object.reshape(1, Pt(3281, 3010), true);
        assert_eq!(object.points[1], Pt(3282, 3282));
        object.translate(Pt(4000, -9999), Pt(6000, 4000));
        let (a, b) = object.bounds();
        assert_eq!((a.1, b.0), (0, 6000));
        assert!(object.valid(Pt(6000, 4000)));
        assert!(!object.hit(a, 5.));
        assert!(object.hit(Pt(a.0 + 500, a.1 + 500), 25.));
    }

    #[test]
    fn curves_and_polygons_pick_the_painted_shape_and_adjust_any_handle() {
        let size = Pt(8000, 4000);
        let mut curve = Object::new(Tool::Curve, Pt(1000, 1000), Style::default(), String::new());
        curve.bend(Pt(7000, 1000), size);
        assert_eq!(curve.points[1], Pt(4000, 3000));
        assert!(curve.valid(size));
        assert!(curve.hit(Pt(4000, 2000), 40.));
        assert!(!curve.hit(Pt(4000, 1000), 40.));
        curve.points.insert(1, Pt(1400, 2400));
        curve.reshape(3, Pt(7600, 900), false);
        assert!(curve.hit(curve.curve_point(0.5), 25.));
        assert_eq!(curve.handles()[3], Pt(7600, 900));

        let mut shape = Object::new(
            Tool::Polygon,
            Pt(1000, 1000),
            Style::default(),
            String::new(),
        );
        shape.points.extend([Pt(3000, 1000), Pt(5000, 1000)]);
        assert!(!shape.valid(size));
        shape.reshape(2, Pt(2000, 3000), false);
        assert!(shape.valid(size));
        assert!(shape.hit(Pt(2000, 1600), 10.));
        assert!(shape.hit(Pt(1500, 2000), 10.));
        assert!(!shape.hit(Pt(1400, 2900), 10.));
    }

    #[test]
    fn spline_picking_and_bounds_follow_the_ink_between_knots() {
        let mut curve = Object::new(
            Tool::Through {
                closed: true,
                tension: 0,
            },
            Pt(6000, 3000),
            Style::default(),
            String::new(),
        );
        curve
            .points
            .extend([Pt(4000, 5000), Pt(2000, 3000), Pt(4000, 1000)]);
        let on_arc = Pt(5414, 4414);
        let inside = Pt(4000, 3000);
        assert!(curve.hit(on_arc, 1.));
        assert!(!curve.hit(inside, 1.));
        assert!(!curve.hit(Pt(5000, 4000), 1.));
        curve.style.fill = Some(0xffffcc);
        assert!(curve.hit(inside, 1.));
        assert!(curve.insertion(inside, 10.).is_none());
        assert_eq!(curve.insertion(on_arc, 25.), Some((1, on_arc)));
        // The four knots of a rotated square fit, but the curve extends
        // beyond them. A whole-object move must keep the ink in the frame.
        curve.points = vec![Pt(500, 500), Pt(4500, 500), Pt(4500, 4500), Pt(500, 4500)];
        let size = Pt(8000, 8000);
        assert!(!curve.valid(size));
        curve.translate(Pt(0, 0), size);
        assert!(curve.valid(size));
        assert_eq!(curve.bounds().0, Pt(0, 0));
    }

    #[test]
    fn pen_keeps_turns_and_arrows_follow_both_endpoints() {
        let mut line = Object::new(Tool::Pen, Pt(100, 100), Style::default(), String::new());
        for i in 1..=7 {
            line.stroke_to(Pt(100 + i * 100, 100));
        }
        line.stroke_to(Pt(800, 700));
        assert_eq!(line.points, [Pt(100, 100), Pt(800, 100), Pt(800, 700)]);
        assert!(!line.hit(Pt(425, 450), 50.));
        let mut arrow = Object::new(Tool::Arrow, Pt(1200, 1200), Style::default(), String::new());
        arrow.reshape(1, Pt(5900, 1300), true);
        assert_eq!(arrow.points[1].1, 1200);
        assert_eq!(arrow.arrow()[2].1 + arrow.arrow()[4].1, 2400);
        arrow.reshape(0, Pt(5910, 2900), true);
        assert_eq!(arrow.points[0].0, 5900);
    }
}
