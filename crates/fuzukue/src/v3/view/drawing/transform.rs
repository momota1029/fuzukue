//! Transform only the selected knots. A drag always starts from the original
//! integers. Round once per preview, never accumulate error from mouse moves.
use super::editing::knot_delta;
use super::geometry::{Object, Pt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Frame {
    pub lo: Pt,
    pub hi: Pt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Grip {
    Corner(usize),
    Turn,
    Body,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Transform {
    Shift(Pt),
    Scale { origin: Pt, x: f64, y: f64 },
    Rotate(f64),
    Mirror(bool),
}

impl Frame {
    pub fn new(object: &Object, knots: &[usize]) -> Option<Self> {
        let mut points = object
            .points
            .iter()
            .enumerate()
            .filter(|(i, _)| knots.is_empty() || knots.contains(i))
            .map(|(_, &p)| p);
        let mut lo = points.next()?;
        let mut hi = lo;
        for p in points {
            lo.0 = lo.0.min(p.0);
            lo.1 = lo.1.min(p.1);
            hi.0 = hi.0.max(p.0);
            hi.1 = hi.1.max(p.1);
        }
        (lo != hi).then_some(Self { lo, hi })
    }

    pub fn corners(self) -> [Pt; 4] {
        [
            self.lo,
            Pt(self.hi.0, self.lo.1),
            self.hi,
            Pt(self.lo.0, self.hi.1),
        ]
    }

    // Keep the rotation handle reachable even for a horizontal or vertical
    // segment. If there is no room outside, put it just inside the frame.
    pub fn lever(self, tol: f32, size: Pt) -> (Pt, Pt) {
        let x = (self.lo.0 + self.hi.0) / 2;
        let distance = (tol * 3.5).ceil() as i32;
        let (y, dy) = if self.lo.1 >= distance + tol as i32 {
            (self.lo.1, -distance)
        } else if self.hi.1 + distance + tol as i32 <= size.1 {
            (self.hi.1, distance)
        } else {
            (self.lo.1, distance)
        };
        (Pt(x, y), Pt(x, y + dy))
    }

    pub fn hit(self, p: Pt, tol: f32, size: Pt) -> Option<Grip> {
        if p.distance(self.lever(tol, size).1) <= tol {
            return Some(Grip::Turn);
        }
        if let Some((k, _)) = self
            .corners()
            .iter()
            .enumerate()
            .map(|(k, &q)| (k, q.distance(p)))
            .filter(|(_, d)| *d <= tol)
            .min_by(|a, b| a.1.total_cmp(&b.1))
        {
            return Some(Grip::Corner(k));
        }
        let r = tol as i32;
        ((self.lo.0 - r..=self.hi.0 + r).contains(&p.0)
            && (self.lo.1 - r..=self.hi.1 + r).contains(&p.1))
        .then_some(Grip::Body)
    }

    pub fn gesture(self, grip: Grip, start: Pt, now: Pt, grid: bool, shift: bool) -> Transform {
        match grip {
            Grip::Body => Transform::Shift(knot_delta(Pt::default(), now - start, grid, shift)),
            Grip::Turn => {
                let Pt(x, y) = self.lo + self.hi;
                let rel = |Pt(u, v): Pt| ((2 * u - x) as f64, (2 * v - y) as f64);
                let (a, b) = rel(start);
                let (c, d) = rel(now);
                let angle = if (c, d) == (0., 0.) || (a, b) == (0., 0.) {
                    0.
                } else {
                    (a * d - b * c).atan2(a * c + b * d).to_degrees()
                };
                Transform::Rotate(if shift {
                    (angle / 15.).round() * 15.
                } else {
                    angle
                })
            }
            Grip::Corner(k) => {
                let at = self.corners()[k];
                let origin = self.corners()[(k + 2) % 4];
                let delta = knot_delta(at, now - start, grid, false);
                let Pt(dx, dy) = at - origin;
                let Pt(u, v) = at + delta - origin;
                let (x, y) = if shift {
                    // Project on the original diagonal. This remains stable
                    // for a flat line and for extremely narrow selections.
                    let (a, b) = (dx as f64, dy as f64);
                    let ratio = (u as f64 * a + v as f64 * b) / (a * a + b * b).max(1.);
                    (ratio, ratio)
                } else {
                    let factor = |m: i32, n: i32| if n == 0 { 1. } else { m as f64 / n as f64 };
                    (factor(u, dx), factor(v, dy))
                };
                Transform::Scale { origin, x, y }
            }
        }
    }

    pub fn apply(self, original: &Object, knots: &[usize], change: Transform) -> Object {
        let mut out = original.clone();
        let Pt(sx, sy) = self.lo + self.hi;
        let (sin, cos) = match change {
            Transform::Rotate(deg) => deg.to_radians().sin_cos(),
            _ => (0., 1.),
        };
        for (i, p) in out.points.iter_mut().enumerate() {
            if !knots.is_empty() && !knots.contains(&i) {
                continue;
            }
            let Pt(x, y) = *p;
            *p = match change {
                Transform::Shift(by) => *p + by,
                Transform::Mirror(true) => Pt(sx - x, y),
                Transform::Mirror(false) => Pt(x, sy - y),
                Transform::Scale { origin, x: a, y: b } => {
                    let Pt(u, v) = *p - origin;
                    origin + Pt((u as f64 * a).round() as i32, (v as f64 * b).round() as i32)
                }
                Transform::Rotate(angle) => {
                    // When width and height have different parity, the new
                    // centre of an integer quarter turn must move by half a
                    // unit. Swap the two fractional bits to avoid drift.
                    let (tx, ty) = if angle.abs().rem_euclid(180.) == 90. {
                        ((sx & !1) | (sy & 1), (sy & !1) | (sx & 1))
                    } else {
                        (sx, sy)
                    };
                    let (a, b) = ((2 * x - sx) as f64, (2 * y - sy) as f64);
                    Pt(
                        ((tx as f64 + cos * a - sin * b) * 0.5).round() as i32,
                        ((ty as f64 + sin * a + cos * b) * 0.5).round() as i32,
                    )
                }
            };
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::geometry::{Style, Tool};
    use super::*;

    fn sample() -> Object {
        let mut o = Object::new(
            Tool::THROUGH,
            Pt(2250, 1700),
            Style::default(),
            String::new(),
        );
        o.points
            .extend([Pt(3500, 1500), Pt(5111, 2400), Pt(6400, 3600)]);
        o.sharp = vec![1];
        o
    }

    #[test]
    fn exact_quarter_turns_for_all_parities_and_overlapping_selections() {
        for dx in 0..2 {
            for dy in 0..2 {
                let mut original = sample();
                original.points[3] = original.points[3] + Pt(dx, dy);
                for knots in [&[][..], &[1, 2, 3], &[0, 2]] {
                    for angle in [90., -90.] {
                        let mut changed = original.clone();
                        for _ in 0..4 {
                            let frame = Frame::new(&changed, knots).unwrap();
                            let next = frame.apply(&changed, knots, Transform::Rotate(angle));
                            let bounds = Frame::new(&next, knots).unwrap();
                            let Pt(w, h) = frame.hi - frame.lo;
                            assert_eq!(bounds.hi - bounds.lo, Pt(h, w));
                            assert_eq!(next.sharp, original.sharp);
                            for (i, p) in original.points.iter().enumerate() {
                                if !knots.is_empty() && !knots.contains(&i) {
                                    assert_eq!(next.points[i], *p)
                                }
                            }
                            changed = next;
                        }
                        assert_eq!(changed, original);
                    }
                }
            }
        }
    }

    #[test]
    fn shift_and_mirrors_act_only_on_the_picked_points_and_keep_the_order() {
        let o = sample();
        let ids = [3, 1];
        let frame = Frame::new(&o, &ids).unwrap();
        for horizontal in [true, false] {
            let op = Transform::Mirror(horizontal);
            let flipped = frame.apply(&o, &ids, op);
            assert_eq!(
                flipped.points[1],
                if horizontal {
                    Pt(6400, 1500)
                } else {
                    Pt(3500, 3600)
                }
            );
            assert_eq!(flipped.sharp, o.sharp);
            assert_eq!(frame.apply(&flipped, &ids, op), o);
        }
        let start = Pt(4000, 2500);
        let op = frame.gesture(Grip::Body, start, Pt(4700, 2730), true, true);
        assert_eq!(frame.apply(&o, &ids, op), o.moved_knots(&ids, Pt(500, 0)));
        assert_eq!(Frame::new(&o, &[2]), None);
    }

    #[test]
    fn corners_scale_about_the_opposite_point_including_flat_selections() {
        let mut o = sample();
        o.points = vec![Pt(1000, 2500), Pt(2000, 3500), Pt(3000, 2500)];
        let frame = Frame::new(&o, &[]).unwrap();
        let op = frame.gesture(Grip::Corner(2), frame.hi, Pt(3498, 4470), true, false);
        let stretched = frame.apply(&o, &[], op);
        assert_eq!(
            stretched.points,
            [Pt(1000, 2500), Pt(2250, 4500), Pt(3500, 2500)]
        );
        let op = frame.gesture(Grip::Corner(2), frame.hi, Pt(5000, 4500), false, true);
        assert_eq!(
            frame.apply(&o, &[], op).points,
            [Pt(1000, 2500), Pt(3000, 4500), Pt(5000, 2500)]
        );
        let ids = [0, 2];
        let flat = Frame::new(&o, &ids).unwrap();
        let op = flat.gesture(Grip::Corner(0), flat.lo, Pt(500, 1000), false, true);
        assert_eq!(
            flat.apply(&o, &ids, op).points,
            [Pt(500, 2500), Pt(2000, 3500), Pt(3000, 2500)]
        );
    }

    #[test]
    fn turning_handle_is_picked_consistently_and_snaps_to_fifteen_degrees() {
        let dim = Pt(20000, 10000);
        let f = Frame {
            lo: Pt(7000, 2500),
            hi: Pt(13000, 7500),
        };
        let (_, lever) = f.lever(200., dim);
        assert_eq!(lever, Pt(10000, 1800));
        assert_eq!(f.hit(lever, 200., dim), Some(Grip::Turn));
        assert_eq!(f.hit(f.lo, 200., dim), Some(Grip::Corner(0)));
        assert_eq!(f.hit(Pt(9500, 5000), 200., dim), Some(Grip::Body));
        assert_eq!(f.hit(Pt(500, 500), 200., dim), None);
        let op = f.gesture(Grip::Turn, lever, Pt(12999, 5100), true, true);
        assert!(matches!(op, Transform::Rotate(90.)));
        let near_top = Frame {
            lo: Pt(7000, 80),
            ..f
        };
        assert!(near_top.lever(200., dim).1 .1 > f.hi.1);
        let full = Frame {
            lo: Pt(500, 60),
            hi: Pt(19000, 9940),
        };
        assert!((1..10000).contains(&full.lever(200., dim).1 .1));
    }
}
