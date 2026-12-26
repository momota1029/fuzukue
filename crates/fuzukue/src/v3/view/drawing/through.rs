//! Local interpolation in drawing coordinates. Keep this in step with
//! tools/tex-layout/through.yu. The editor needs the same fractional cubics
//! during a pointer gesture, before the manuscript is passed to Yumark.
use super::geometry::Pt;
use kurbo::{BezPath, ParamCurve, ParamCurveNearest, PathSeg, Point, Vec2};

#[cfg(test)]
#[path = "through/tests.rs"] // Also compiled by tools/through-editor via #[path].
mod tests;

#[derive(Clone, Copy)]
struct Evidence {
    factor: f64,
    residual: Vec2,
    error: f64,
    variation: f64,
}

impl Evidence {
    // Equally spaced angles on any affine image of a circle satisfy
    // x + z = 2 cos(angle) y. Compare the residual with the difference
    // of signed circumcircle curvatures, clearing their denominators.
    fn measure(x: Vec2, y: Vec2, z: Vec2, one_sided: bool) -> Self {
        let (m, n, o) = (x.length(), y.length(), z.length());
        let scale = m + 2. * n + o;
        let factor = ((x + z).dot(y) / (n * n)).clamp(-1., 2.);
        let residual = x + z - y * factor;
        let diff =
            x.cross(y) * (y + z).length() / (m * n) - y.cross(z) * (x + y).length() / (n * o);
        let mut variation = 2. * diff.abs() / scale;
        if one_sided {
            // Consecutive triples may have the same circumradius even
            // on a parabola. Check for constant second differences when
            // there is no fifth point to disambiguate the boundary.
            let bend = (x - y).length() + (z - y).length();
            if bend > 0. {
                let change = (x + z - y * 2.).length() / bend;
                variation = variation.max(0.5 / (1. + (8. * change).powi(2)));
            }
        }
        Self {
            factor,
            residual,
            error: residual.length() / scale,
            variation,
        }
    }

    fn average(self, other: Self) -> Self {
        Self {
            factor: (self.factor + other.factor) * 0.5,
            residual: self.residual.lerp(other.residual, 0.5),
            error: (self.error + other.error) * 0.5,
            variation: (self.variation + other.variation) * 0.5,
        }
    }
}

#[derive(Clone, Copy)]
struct End {
    velocity: Vec2,
    cosine: f64,
    chord: Vec2,
    extension: f64,
}

impl End {
    fn reversal(chord: Vec2) -> Self {
        Self {
            velocity: Vec2::ZERO,
            cosine: 0.,
            chord,
            extension: 0.,
        }
    }

    fn extrapolate(self, d: Vec2) -> Self {
        let c = self.cosine;
        let reflected = d * (2. * c) - self.velocity + (d - self.chord) / c.max(0.5);
        let proposal = d.lerp(reflected, self.extension);
        // Keep a regular endpoint and limit its turn to a quarter turn
        // relative to the next knot, even when the next chord is tiny.
        let s = proposal + d * (1. / 32. - proposal.dot(d) / d.length_squared()).max(0.);
        let p = s.dot(self.velocity);
        let velocity = if p < 0. {
            s.lerp(d, -p / (d.dot(self.velocity).max(0.) - p))
        } else {
            s
        };
        Self { velocity, ..self }
    }

    fn weights(self) -> (f64, f64) {
        let c = self.cosine;
        // Balance radius and curvature error, retaining the exact midpoint
        // on a symmetric circle interval via a + 15 b = 8 / (1 + c).
        let a = (2. - (1. - c).powi(2) / (4. - c * c)) / (9. * (1. + c));
        (a, (8. / (1. + c) - a) / 15.)
    }
}

fn limit(v: Vec2, max: f64) -> Vec2 {
    let length = v.length();
    if length > max {
        v * (max / length)
    } else {
        v
    }
}

fn frame(x: Vec2, y: Vec2, evidence: Option<Evidence>) -> (End, End) {
    let (m, n) = (x.length(), y.length());
    let (u, v) = (x / m, y / n);
    let turn = u.dot(v);
    if turn < -0.99999999999999 {
        return (End::reversal(x), End::reversal(y));
    }
    let Some(e) = evidence else {
        // Three open points determine a quadratic at centripetal times.
        // Use its derivative on both sides of the middle point.
        let (a, b) = (m.sqrt(), n.sqrt());
        let tangent = (u + v) / (a + b);
        let side = |chord, weight| End {
            velocity: tangent * weight,
            cosine: 1.,
            chord,
            extension: 1.,
        };
        return (side(x, m * b), side(y, n * a));
    };
    let damp = (2. * (1. + turn)).min(1.);
    let h = m.min(n);
    let ratio = (4. * h / m.max(n)).min(1.);
    // The floor in the denominator prevents jitter near a circle.
    let penalty = e.error * (1. + 8. * e.error.powi(2));
    let room = e.variation.powi(2) / (1. / 16. + penalty.powi(2));
    let slack = damp * ratio.powi(4) * room.min(4.);
    let correction = limit(-e.residual / 6., h * (slack / 8.).min(0.25));
    let alpha = (2. + e.factor).sqrt() / 2.;
    let common = (x + y + 2. * correction).length_squared() / (2. + e.factor);
    let reach = |len: f64| {
        let bound = len.min(2. * h);
        (common / len).clamp(bound / (1. + slack), bound * (1. + slack))
    };
    let (a, b) = (reach(m), reach(n));
    let (l, r) = if turn < 0. {
        (a.min(-b / turn), b.min(-a / turn))
    } else {
        (a, b)
    };

    // The common shift keeps the tangent inside both forward half-planes.
    // The weights m*l and n*r are proportional to the squared speeds.
    let base = x.lerp(y, m * l / (m * l + n * r));
    let shift = limit(correction, 0.5 * base.dot(u).min(base.dot(v)).max(0.));
    let tangent = (base + shift).normalize();
    let side = |d: Vec2, len: f64, reach: f64| {
        let speed = (len * reach * damp).sqrt();
        let cosine = (tangent.dot(d) / len).clamp(0., 1.);
        End {
            velocity: tangent * speed,
            cosine: alpha.clamp(cosine - slack / 4., cosine + slack / 4.),
            chord: d + shift,
            extension: ((speed / len).powi(2) + slack).min(1.) / (1. + (8. * e.error).powi(2)),
        }
    };
    (side(x, m, l), side(y, n, r))
}

fn span(path: &mut BezPath, p: Point, q: Point, left: End, right: End, slack: f64) {
    let d = q - p;
    let len2 = d.length_squared();
    let (s, t) = (left.velocity, right.velocity);
    let (a, b) = left.weights();
    let (k, j) = right.weights();
    let mismatch = s + t - d * (left.cosine + right.cosine);
    let reach = slack / (1. + mismatch.length_squared() / len2).sqrt();

    // Enforce u*g² + v*g <= 0.97 so the inner controls stay ordered in
    // chord projection. Scaling the normal term quadratically preserves G².
    let u = 6. * (a * a * left.chord.dot(d) + k * k * right.chord.dot(d)) / len2;
    let v = (b * s.dot(d) + j * t.dot(d)) / len2;
    let limit = 0.97;
    let g = reach.min(2. * limit / ((v * v + 4. * limit * u).sqrt() + v));
    let p1 = p + s * (a * g);
    let p2 = p + s * (b * g) + left.chord * (6. * (a * g).powi(2));
    let q1 = q - t * (k * g);
    let q2 = q - t * (j * g) - right.chord * (6. * (k * g).powi(2));

    // Insert each interior knot twice, without sampling or fitting.
    let l = p1.midpoint(p2);
    let r = q1.midpoint(q2);
    let u1 = p2.lerp(q2, 1. / 3.);
    let u2 = q2.lerp(p2, 1. / 3.);
    path.curve_to(p1, l, l.midpoint(u1));
    path.curve_to(u1, u2, u2.midpoint(r));
    path.curve_to(r, q1, q);
}

fn point(Pt(x, y): Pt) -> Point {
    Point::new(x as f64, y as f64)
}

pub(super) fn path(points: &[Pt], closed: bool, tension: u8, corners: &[usize]) -> BezPath {
    let mut knots: Vec<_> = points.iter().copied().map(point).collect();
    knots.dedup();
    if closed && knots.len() > 1 && knots.first() == knots.last() {
        knots.pop();
    }
    interpolate(&knots, closed, f64::from(tension) / 100., corners)
}

fn interpolate(knots: &[Point], closed: bool, tension: f64, corners: &[usize]) -> BezPath {
    let n = knots.len();
    let mut path = BezPath::new();
    if n < 2 {
        return path;
    }
    path.move_to(knots[0]);
    if n == 2 || tension == 1. {
        for &p in &knots[1..] {
            path.line_to(p);
        }
    } else {
        let count = if closed { n } else { n - 1 };
        let chord = |i: usize| knots[(i + 1) % n] - knots[i % n];
        // At a corner the runs on either side behave exactly like two
        // independent open interpolants, but share one path for stroke/fill.
        let mut boundary = vec![false; n];
        if !closed {
            boundary[0] = true;
            boundary[n - 1] = true;
        }
        for &k in corners {
            if let Some(stop) = boundary.get_mut(k) {
                *stop = true;
            }
        }
        let mut frames = vec![None; n];
        for (i, slot) in frames.iter_mut().enumerate() {
            if boundary[i] {
                continue;
            }
            let (x, y) = (chord(i + n - 1), chord(i));
            let first = boundary[(i + n - 1) % n];
            let last = boundary[(i + 1) % n];
            let one_sided = first || last;
            let prev = (!first).then(|| Evidence::measure(y, x, chord(i + n - 2), one_sided));
            let next = (!last).then(|| Evidence::measure(x, y, chord(i + 1), one_sided));
            let evidence = match (prev, next) {
                (Some(a), Some(b)) => Some(a.average(b)),
                (a, b) => a.or(b),
            };
            *slot = Some(frame(x, y, evidence));
        }
        for i in 0..count {
            let j = (i + 1) % n;
            let (left, right) = match (frames[i], frames[j]) {
                (Some((_, a)), Some((b, _))) => (a, b),
                (None, Some((b, _))) => (b.extrapolate(chord(i)), b),
                (Some((_, a)), None) => (a, a.extrapolate(chord(i))),
                (None, None) => {
                    // A straight interval also emits three cubics. Keep
                    // stroke hit testing indexed uniformly by knot pair.
                    let straight = End {
                        velocity: chord(i),
                        cosine: 1.,
                        chord: chord(i),
                        extension: 0.,
                    };
                    (straight, straight)
                }
            };
            span(&mut path, knots[i], knots[j], left, right, 1. - tension);
        }
    }
    if closed {
        path.close_path();
    }
    path
}

/// The input interval and the point on the actual stroke nearest the click.
pub(super) fn nearest(path: &BezPath, p: Pt, radius: f32) -> Option<(usize, Pt)> {
    let at = point(p);
    let r = f64::from(radius);
    path.segments()
        .enumerate()
        .filter_map(|(index, seg)| {
            // Most spans of a long path are far from the pointer. Skip
            // the root finder only outside the convex hull's bounding box.
            let ends = kurbo::Rect::from_points(seg.start(), seg.end());
            let bounds = match seg {
                PathSeg::Cubic(c) => ends.union_pt(c.p1).union_pt(c.p2),
                PathSeg::Quad(c) => ends.union_pt(c.p1),
                PathSeg::Line(_) => ends,
            };
            if at.x < bounds.x0 - r
                || at.x > bounds.x1 + r
                || at.y < bounds.y0 - r
                || at.y > bounds.y1 + r
            {
                return None;
            }
            let near = seg.nearest(at, 0.01);
            if near.distance_sq > r * r {
                return None;
            }
            let span = if matches!(seg, PathSeg::Cubic(_)) {
                index / 3
            } else {
                index
            };
            let q = seg.eval(near.t);
            Some((
                near.distance_sq,
                span,
                Pt(q.x.round() as i32, q.y.round() as i32),
            ))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, span, pt)| (span, pt))
}
