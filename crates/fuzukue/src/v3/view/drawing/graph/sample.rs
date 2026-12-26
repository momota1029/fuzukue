//! Clipping happens in a unit square before conversion to drawing units.
//! This keeps huge values near a pole out of the tessellator and PDF.
use super::super::geometry::{Pt, Style};
use super::{Equation, Graph, Limits};

type Pair = [f64; 2];
const STEPS: usize = 256;
const AXIS_COLOR: u32 = 0x667e89;
const GUIDE_COLOR: u32 = 0xd9e4e7;
pub(crate) const LABEL_COLOR: u32 = 0x435c68;

#[derive(Debug)]
pub(crate) struct Stroke {
    pub color: u32,
    pub width: f64,
    pub points: Vec<(bool, Pair)>, // true starts a new subpath
}

impl Stroke {
    fn new(color: u32, width: f64) -> Self {
        Self {
            color,
            width,
            points: Vec::new(),
        }
    }
    fn line(&mut self, a: Pair, b: Pair) {
        self.points.push((true, a));
        self.points.push((false, b));
    }
}

#[derive(Debug)]
pub(crate) struct Geometry {
    pub strokes: Vec<Stroke>,
    pub labels: Vec<(Pair, String)>,
    pub font: f64,
    pub visible: bool,
}

fn ticks(low: f64, high: f64, divisions: f64) -> Vec<(f64, String)> {
    let mut step = (high - low) / divisions;
    let mut power = 0i32;
    let mut factor = 1.;
    while step < 1. {
        step *= 10.;
        factor /= 10.;
        power -= 1;
    }
    while step >= 10. {
        step /= 10.;
        factor *= 10.;
        power += 1;
    }
    let m = if step < 1.5 {
        1
    } else if step < 3.5 {
        2
    } else if step < 7.5 {
        5
    } else {
        10
    };
    let stride = factor * m as f64;
    let first = (low / stride).floor() as i64;
    (first..=first + 16)
        .filter_map(|i| {
            let v = stride * i as f64;
            if v < low - stride * 1.0e-9 || v > high + stride * 1.0e-9 {
                return None;
            }
            let n = m * i;
            let label = if n == 0 {
                "0".to_owned()
            } else if power < 0 {
                format!("{:.*}", (-power) as usize, v).replace('-', "−")
            } else {
                format!("{}", n * 10i64.pow(power as u32)).replace('-', "−")
            };
            Some((v, label))
        })
        .collect()
}

impl Equation {
    pub(super) fn point(&self, t: f64, params: [f64; 3]) -> Pair {
        match self {
            Self::Y(y) => [t, y.eval(t, params)],
            Self::X(x) => [x.eval(t, params), t],
            Self::Parametric { x, y, .. } => [x.eval(t, params), y.eval(t, params)],
        }
    }

    fn domain(&self, limits: Limits) -> Pair {
        let [x0, x1, y0, y1] = limits.0;
        match self {
            Self::Y(_) => [x0, x1],
            Self::X(_) => [y0, y1],
            Self::Parametric { start, end, .. } => [*start, *end],
        }
    }
}

impl Limits {
    fn unit(self, [x, y]: Pair) -> Pair {
        let [x0, x1, y0, y1] = self.0;
        [(x - x0) / (x1 - x0), (y1 - y) / (y1 - y0)]
    }
}

fn inside_number(p: Pair) -> bool {
    p.iter().all(|v| v.abs() < 1.0e12)
}

fn clip(p: Pair, q: Pair) -> Option<(Pair, Pair, Pair)> {
    if !inside_number(p) || !inside_number(q) {
        return None;
    }
    let mut lo: f64 = 0.;
    let mut hi: f64 = 1.;
    for i in 0..2 {
        let d = q[i] - p[i];
        if d == 0. {
            if !(0. ..=1.).contains(&p[i]) {
                return None;
            }
            continue;
        }
        let a = -p[i] / d;
        let b = (1. - p[i]) / d;
        lo = lo.max(a.min(b));
        hi = hi.min(a.max(b));
    }
    if hi <= lo {
        return None;
    }
    let at = |t: f64| [0, 1].map(|i| (p[i] + (q[i] - p[i]) * t).clamp(0., 1.));
    Some((at(lo), at(hi), [lo, hi]))
}

fn screen([w, h]: Pair, [u, v]: Pair) -> Pair {
    [(0.1 + 0.8 * u) * w, (0.1 + 0.8 * v) * h]
}

impl Graph {
    // Intersections are reading aids, never written to the drawing. Use
    // the visible polyline itself, including its clipping and pen lifts.
    // These are approximate crossings, not algebraic roots or tangencies.
    pub fn crossings(&self) -> Vec<Pair> {
        let mut segments = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            let path = self.sample(row, [1., 1.], Self::default_style(i));
            for (j, p) in path.points.windows(2).enumerate() {
                if !p[1].0 {
                    let end = path.points.get(j + 2).is_none_or(|next| next.0);
                    segments.push(Segment {
                        curve: i,
                        a: p[0].1,
                        b: p[1].1,
                        end,
                    });
                }
            }
        }
        if self.axes {
            let [x, y] = screen([1., 1.], self.limits.unit([0., 0.]));
            if (0.1..=0.9).contains(&x) {
                segments.push(Segment {
                    curve: usize::MAX,
                    a: [x, 0.1],
                    b: [x, 0.9],
                    end: true,
                });
            }
            if (0.1..=0.9).contains(&y) {
                segments.push(Segment {
                    curve: usize::MAX,
                    a: [0.1, y],
                    b: [0.9, y],
                    end: true,
                });
            }
        }
        segments.sort_unstable_by(|a, b| a.left().total_cmp(&b.left()));
        let mut hits: Vec<Pair> = vec![];
        for (i, s) in segments.iter().enumerate() {
            for other in &segments[i + 1..] {
                if other.left() > s.a[0].max(s.b[0]) {
                    break;
                }
                if let Some([u, v]) = s.cross(other) {
                    if !hits.iter().any(|p| (p[0] - u).hypot(p[1] - v) < 1.0e-6) {
                        hits.push([u, v]);
                        if hits.len() == 96 {
                            return hits;
                        }
                    }
                }
            }
        }
        hits
    }

    /// Leave independent coordinates alone. Fit dependent coordinates
    /// using the same samples as the plot, including ones outside the view.
    pub fn fit(&self, size: Pt) -> Limits {
        let [x0, x1, y0, y1] = self.limits.0;
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        let mut keep = [false; 2];
        for row in &self.rows {
            keep[0] |= matches!(row, Equation::Y(_));
            keep[1] |= matches!(row, Equation::X(_));
            let [lo, hi] = row.domain(self.limits);
            for i in 0..=STEPS {
                let p = row.point(lo + (hi - lo) * i as f64 / STEPS as f64, self.params);
                if p.iter().all(|v| v.abs() <= 10_000.) {
                    for k in 0..2 {
                        if (k == 0 && matches!(row, Equation::Y(_)))
                            || (k == 1 && matches!(row, Equation::X(_)))
                        {
                            continue;
                        }
                        low[k] = low[k].min(p[k]);
                        high[k] = high[k].max(p[k]);
                    }
                }
            }
        }
        let axis = |k: usize, a: f64, b: f64| {
            if !low[k].is_finite() {
                return [a, b];
            }
            let pad = if low[k] == high[k] {
                1.
            } else {
                ((high[k] - low[k]) * 0.1).max(0.0001)
            };
            let (left, right) = ((low[k] - pad).max(-10_000.), (high[k] + pad).min(10_000.));
            if keep[k] {
                [left.min(a), right.max(b)]
            } else {
                [left, right]
            }
        };
        let [a, b] = axis(0, x0, x1);
        let [c, d] = axis(1, y0, y1);
        let view = self.limits.adjust([a, b, c, d]);
        if keep == [false; 2] {
            view.equal_scale(size)
        } else {
            view
        }
    }

    // Picking, tracing and direct manipulation must all respect the same
    // clipped intervals and pen lifts as the path that is actually painted.
    pub fn hit(&self, cursor: Pair, pixels: Pair, radius: f64) -> Option<usize> {
        self.pick(cursor, pixels, radius, None).map(|(row, _)| row)
    }

    pub(super) fn pick(
        &self,
        cursor: Pair,
        pixels: Pair,
        radius: f64,
        preferred: Option<usize>,
    ) -> Option<(usize, Pair)> {
        let mut closest = None;
        let mut best = radius;
        for (i, eq) in self.rows.iter().enumerate() {
            if let Some((dist, interval)) = self.nearest(eq, cursor, pixels) {
                // At a crossing favor the selected row within half a pixel.
                let score = if preferred == Some(i) {
                    dist - 0.5
                } else {
                    dist
                };
                if dist <= radius && score <= best {
                    closest = Some((i, interval));
                    best = score;
                }
            }
        }
        closest
    }

    fn nearest(&self, eq: &Equation, cursor: Pair, pixels: Pair) -> Option<(f64, Pair)> {
        let [x, y] = [cursor[0] * pixels[0], cursor[1] * pixels[1]];
        let mut best = f64::INFINITY;
        let mut result = None;
        self.segments(eq, pixels, |_, a, b, interval| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let t = (((x - a[0]) * dx + (y - a[1]) * dy) / (dx * dx + dy * dy).max(1e-20))
                .clamp(0., 1.);
            let d = (x - a[0] - t * dx).hypot(y - a[1] - t * dy);
            if d < best {
                best = d;
                result = Some((d, interval));
            }
        });
        result
    }

    // Refine the projection inside the visible interval. Include both
    // endpoints so that vertices and points on the frame can be held exactly.
    pub(super) fn project(&self, eq: &Equation, cursor: Pair, pixels: Pair, interval: Pair) -> f64 {
        let [mut l, mut r] = interval;
        let distance = |t| {
            let p = screen(pixels, self.limits.unit(eq.point(t, self.params)));
            let d = (p[0] - cursor[0] * pixels[0]).hypot(p[1] - cursor[1] * pixels[1]);
            if d.is_finite() {
                d
            } else {
                f64::INFINITY
            }
        };
        for _ in 0..36 {
            let x = l + (r - l) / 3.;
            let y = r - (r - l) / 3.;
            if distance(x) < distance(y) {
                r = y;
            } else {
                l = x;
            }
        }
        [interval[0], interval[1], (l + r) * 0.5]
            .into_iter()
            .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
            .unwrap()
    }

    fn sample(&self, eq: &Equation, size: Pair, style: Style) -> Stroke {
        let mut path = Stroke::new(style.color, style.width as f64);
        self.segments(eq, size, |restart, a, b, _| {
            if restart {
                path.points.push((true, a));
            }
            path.points.push((false, b));
        });
        path
    }

    fn segments(&self, eq: &Equation, size: Pair, mut visit: impl FnMut(bool, Pair, Pair, Pair)) {
        let [lo, hi] = eq.domain(self.limits);
        let at = |i: f64| {
            let world = eq.point(lo + (hi - lo) * i / STEPS as f64, self.params);
            self.limits.unit(world)
        };
        let mut previous = at(0.);
        let mut continuous = false;
        for i in 1..=STEPS {
            let p = previous;
            let q = at(i as f64);
            previous = q;
            let restart = !continuous;
            continuous = false;
            let Some((a, b, within)) = clip(p, q) else {
                continue;
            };
            // A jump across the viewport might be a steep straight line.
            // Its midpoint must remain close to the chord. Opposite sides
            // of 1/(x-c) or tan(x) must never be joined across the pole.
            if (p[0] - q[0]).abs() > 0.5 || (p[1] - q[1]).abs() > 0.5 {
                let m = at(i as f64 - 0.5);
                if !inside_number(m) || (0..2).any(|k| (2. * m[k] - p[k] - q[k]).abs() > 0.2) {
                    continue;
                }
            }
            let domain = within.map(|k| lo + (hi - lo) * (i as f64 - 1. + k) / STEPS as f64);
            visit(restart, screen(size, a), screen(size, b), domain);
            continuous = q.iter().all(|n| (0. ..=1.).contains(n));
        }
    }

    pub fn geometry(&self, Pt(w, h): Pt, first: Style) -> Geometry {
        let size = [w as f64, h as f64];
        let font = (size[0] / 38.).min(size[1] / 19.);
        let [x0, x1, y0, y1] = self.limits.0;
        let [u, v] = self.limits.unit([0., 0.]).map(|n| n.clamp(0., 1.));
        let [a, b] = screen(size, [u, v]);
        let mut labels = vec![];
        let mut guides = Stroke::new(GUIDE_COLOR, font * 0.032);
        let mut axes = Stroke::new(AXIS_COLOR, font * 0.06);
        if self.axes {
            axes.line([size[0] * 0.1, b], [size[0] * 0.9, b]);
            axes.line([a, size[1] * 0.1], [a, size[1] * 0.9]);
        }
        // Labels live outside the data rectangle. Even if many curves
        // cross at the same tick they cannot obscure a digit.
        let mut last_right = 0.;
        for (value, text) in ticks(x0, x1, 8.) {
            let x = screen(size, self.limits.unit([value, 0.]))[0];
            if self.grid {
                guides.line([x, size[1] * 0.1], [x, size[1] * 0.9]);
            }
            if self.axes && (x - a).abs() > font * 0.6 {
                axes.line([x, b - font * 0.18], [x, b + font * 0.18]);
            }
            let half = font * 0.3 * text.chars().count() as f64;
            if self.axes && x - half > last_right && x + half < size[0] {
                labels.push(([x, size[1] * 0.9 + font * 0.92], text));
                last_right = x + half + font * 0.3;
            }
        }
        for (value, text) in ticks(y0, y1, 4.) {
            let y = screen(size, self.limits.unit([0., value]))[1];
            if self.grid {
                guides.line([size[0] * 0.1, y], [size[0] * 0.9, y]);
            }
            if self.axes && (y - b).abs() > font * 0.8 {
                axes.line([a - font * 0.18, y], [a + font * 0.18, y]);
            }
            let half = font * 0.3 * text.chars().count() as f64;
            let left = size[0] * 0.1 - font * 0.4 - half;
            if self.axes && left > half {
                labels.push(([left, y], text));
            }
        }
        let mut strokes = vec![];
        if self.grid {
            strokes.push(guides);
        }
        if self.axes {
            strokes.push(axes);
        }
        let mut visible = false;
        for (i, row) in self.rows.iter().enumerate() {
            let path = self.sample(row, size, self.style(i, first));
            visible |= !path.points.is_empty();
            strokes.push(path);
        }
        Geometry {
            strokes,
            labels,
            font,
            visible,
        }
    }

    // Read exact values for Cartesian curves. Parametric curves can pass
    // through the same x more than once, so use the nearest sample interval.
    pub fn trace(&self, row: usize, cursor: Pair) -> Option<Pair> {
        let eq = self.rows.get(row)?;
        let [x, y] = self.limits.world(cursor);
        let t = match eq {
            Equation::Y(_) => x,
            Equation::X(_) => y,
            Equation::Parametric { .. } => {
                let (_, interval) = self.nearest(eq, cursor, [1.; 2])?;
                self.project(eq, cursor, [1.; 2], interval)
            }
        };
        let value = eq.point(t, self.params);
        inside_number(value).then_some(value)
    }

    pub fn position(&self, value: Pair) -> Option<Pair> {
        let uv = self.limits.unit(value);
        uv.iter()
            .all(|t| (0. ..=1.).contains(t))
            .then(|| screen([1., 1.], uv))
    }
}

struct Segment {
    curve: usize,
    a: Pair,
    b: Pair,
    end: bool,
}

impl Segment {
    fn left(&self) -> f64 {
        self.a[0].min(self.b[0])
    }

    fn cross(&self, other: &Self) -> Option<Pair> {
        if self.curve == other.curve
            || self.a[1].max(self.b[1]) < other.a[1].min(other.b[1])
            || other.a[1].max(other.b[1]) < self.a[1].min(self.b[1])
        {
            return None;
        }
        let delta = |a: Pair, b: Pair| [b[0] - a[0], b[1] - a[1]];
        let det = |a: Pair, b: Pair| a[0] * b[1] - a[1] * b[0];
        let d = delta(self.a, self.b);
        let e = delta(other.a, other.b);
        let den = det(d, e);
        if den.abs() < 1.0e-16 {
            return None;
        }
        let offset = delta(self.a, other.a);
        let t = det(offset, e) / den;
        let u = det(offset, d) / den;
        // Include a shared vertex only once, at the start of its segment.
        let within = |t: f64, end: bool| t >= 0. && (t < 1. || (end && t <= 1.));
        (within(t, self.end) && within(u, other.end))
            .then_some([self.a[0] + t * d[0], self.a[1] + t * d[1]])
    }
}
