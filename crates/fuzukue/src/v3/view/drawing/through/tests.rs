use super::*;
use kurbo::{CubicBez, ParamCurveDeriv, PathEl};
use std::f64::consts::TAU;

fn interpolate(points: &[Point], closed: bool, tension: f64) -> BezPath {
    super::interpolate(points, closed, tension, &[])
}

fn cubics(path: &BezPath) -> Vec<CubicBez> {
    path.segments()
        .map(|s| match s {
            PathSeg::Cubic(c) => c,
            _ => panic!("expected a cubic"),
        })
        .collect()
}

fn jet(c: CubicBez, t: f64) -> (Vec2, Vec2, f64) {
    let v = c.deriv().eval(t).to_vec2();
    let a = c.deriv().deriv().eval(t).to_vec2();
    (v, a, v.cross(a) / v.length().powi(3))
}

fn check_joins(points: &[Point], closed: bool, tension: f64) {
    let pieces = cubics(&interpolate(points, closed, tension));
    let count = if closed {
        points.len()
    } else {
        points.len() - 1
    };
    assert_eq!(pieces.len(), count * 3);
    for (i, part) in pieces.as_chunks::<3>().0.iter().enumerate() {
        let end = points[(i + 1) % points.len()];
        assert_eq!(part[0].p0, points[i]);
        assert_eq!(part[2].p3, end);
        let d = end - points[i];
        for (j, &c) in part.iter().enumerate() {
            // A strictly advancing Bernstein projection inside each span
            // rules out a loop, even when an endpoint tangent is vertical.
            for v in [c.p1 - c.p0, c.p2 - c.p1, c.p3 - c.p2] {
                assert!(v.dot(d) >= -1e-11 * d.length_squared(), "{c:?}");
            }
            assert!((c.p2 - c.p1).dot(d) > 0.);
            let k = i * 3 + j + 1;
            if k == pieces.len() && !closed {
                break;
            }
            let next = pieces[k % pieces.len()];
            assert_eq!(c.p3, next.p0);
            let (v, a, left) = jet(c, 1.);
            let (w, b, right) = jet(next, 0.);
            assert!(v.dot(w) > 0.);
            assert!(v.normalize().cross(w.normalize()).abs() < 1e-9);
            assert!(
                (left - right).abs() < 1e-8 * (1. + left.abs()),
                "{left} {right}"
            );
            if j < 2 {
                assert!((v - w).length() < 1e-9 && (a - b).length() < 1e-9);
            }
        }
    }
}

#[test]
fn regular_knots_join_in_position_tangent_and_signed_curvature() {
    let points = [
        (3., 4.),
        (7., 5.),
        (8., -3.),
        (21., 4.),
        (20., 7.),
        (16., 5.),
        (8., 10.),
    ]
    .map(Point::from);
    for closed in [false, true] {
        for tension in [0., 0.27, 0.8] {
            check_joins(&points, closed, tension);
        }
    }
}

#[test]
fn three_open_points_follow_a_quadratic_at_centripetal_times() {
    let [p, q, r] = [(0., 0.), (3., -4.), (15., 1.)].map(Point::from);
    let points = [p, q, r];
    check_joins(&points, false, 0.);
    let a = q.distance(p).sqrt();
    let b = r.distance(q).sqrt();
    // Independent Lagrange interpolant at times -a, 0 and b.
    let expected = |t: f64| {
        q + (p - q) * (t * (t - b) / (a * (a + b))) + (r - q) * (t * (t + a) / (b * (a + b)))
    };
    for (i, part) in cubics(&interpolate(&points, false, 0.)).iter().enumerate() {
        for j in 0..=8 {
            let t = j as f64 / 8.;
            let u = (i as f64 + t) / 3. - 1.;
            let time = if i < 3 { a * u } else { b * u };
            assert!(part.eval(t).distance(expected(time)) < 1e-11);
        }
    }
}

#[test]
fn open_boundaries_distinguish_constant_second_differences() {
    // The four points are also concyclic. Both edge frames see the
    // same constant second difference and should reproduce the parabola.
    let points = [-2., -2. / 3., 2. / 3., 2.].map(|x| Point::new(x, x * x));
    check_joins(&points, false, 0.);
    for part in cubics(&interpolate(&points, false, 0.)) {
        for i in 0..=32 {
            let p = part.eval(i as f64 / 32.);
            assert!((p.x * p.x - p.y).abs() < 1e-11);
        }
    }
}

#[test]
fn curvature_can_decrease_across_an_input_point() {
    // Samples of y = x(x-1)/2. The knot at (1,0) is not a curvature maximum.
    let p = [(0., 0.), (1., 0.), (2., 1.), (3., 3.), (4., 6.)].map(Point::from);
    let pieces = cubics(&interpolate(&p, false, 0.));
    let before = jet(pieces[2], 0.99).2;
    let at = jet(pieces[2], 1.).2;
    let after = jet(pieces[3], 0.01).2;
    assert!(before > at && at > after && after > 0.);
    assert!((at - jet(pieces[3], 0.).2).abs() < 1e-10);
}

#[test]
fn adversarial_spacing_never_reverses_chord_projection() {
    let mut state = 31415926_u32;
    let mut coordinate = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state % 100_000) as i32
    };
    for i in 0..2048 {
        let mut points: [Pt; 7] = std::array::from_fn(|_| Pt(coordinate(), coordinate()));
        let a = points[2];
        points[3] = a + Pt(1, 0);
        if i % 3 == 0 {
            points[4] = a + Pt(-50_000, 1);
        }
        let path = path(&points, i % 2 == 0, (i % 100) as u8, &[]);
        assert!(path.is_finite());
        for (i, span) in cubics(&path).as_chunks::<3>().0.iter().enumerate() {
            let chord = point(points[(i + 1) % points.len()]) - point(points[i]);
            for piece in span {
                let scale = chord.length();
                assert!((piece.p1 - piece.p0).dot(chord) >= -1e-8 * scale);
                assert!((piece.p2 - piece.p1).dot(chord) > 0.);
                assert!((piece.p3 - piece.p2).dot(chord) >= -1e-8 * scale);
            }
        }
    }
}

#[test]
fn changing_one_knot_leaves_all_distant_spans_bit_identical() {
    let mut points: Vec<_> = (0..21)
        .map(|i| Point::new(i as f64, (i as f64).sin()))
        .collect();
    for closed in [false, true] {
        let before = cubics(&interpolate(&points, closed, 0.));
        points[10].y += 2.;
        let after = cubics(&interpolate(&points, closed, 0.));
        assert_eq!(before[..21], after[..21]);
        assert_eq!(before[39..], after[39..]);
        assert_ne!(before[29], after[29]);
    }
}

#[test]
fn the_four_cardinal_points_and_an_affine_image_use_the_same_circle_model() {
    for (n, aspect, bound) in [(4, 1., 4.82e-5), (8, 4., 8.25e-7)] {
        let points: Vec<_> = (0..n)
            .map(|i| {
                let angle = TAU * (i as f64 + 0.25) / n as f64;
                Point::new(angle.cos(), angle.sin() * aspect)
            })
            .collect();
        check_joins(&points, true, 0.);
        for c in cubics(&interpolate(&points, true, 0.)) {
            for i in 0..=100 {
                let p = c.eval(i as f64 / 100.);
                assert!((p.x.hypot(p.y / aspect) - 1.).abs() < bound);
                if aspect == 1. {
                    assert!((jet(c, i as f64 / 100.).2 - 1.).abs() < 0.00285);
                }
            }
        }
    }
}

#[test]
fn coincident_points_tight_turns_and_exact_retracing_stay_finite() {
    let (a, b, c) = (Pt(0, 0), Pt(40000, 0), Pt(1, 1));
    assert!(path(&[a, a, a], false, 0, &[]).is_empty());
    assert_eq!(
        path(&[a, b, b, c, a], true, 30, &[]),
        path(&[a, b, c], true, 30, &[])
    );
    for points in [[a, b, a, c], [a, b, c, b], [b, c, a, b]] {
        let path = path(&points, false, 0, &[]);
        assert!(path.is_finite());
        for (part, ends) in cubics(&path)
            .as_chunks::<3>()
            .0
            .iter()
            .zip(points.windows(2))
        {
            let d = point(ends[1]) - point(ends[0]);
            for piece in part {
                for t in [0.01, 0.5, 0.99] {
                    assert!(piece.deriv().eval(t).to_vec2().dot(d) > 0.);
                }
            }
        }
    }
    assert_eq!(
        path(&[a, b, c], true, 100, &[]).elements(),
        &[
            PathEl::MoveTo(point(a)),
            PathEl::LineTo(point(b)),
            PathEl::LineTo(point(c)),
            PathEl::ClosePath
        ]
    );
}

#[test]
fn reversing_and_rescaling_a_path_preserves_its_shape() {
    let points = [(1., 2.), (1., 7.), (4., 3.), (4., 4.), (9., 5.)].map(Point::from);
    let transform = |p: Point| Point::new(142. - 4.5 * p.y, 8. + 4.5 * p.x);
    let transformed: Vec<_> = points.iter().rev().copied().map(transform).collect();
    let left = cubics(&interpolate(&points, false, 0.35));
    let right = cubics(&interpolate(&transformed, false, 0.35));
    for (l, r) in left.iter().zip(right.iter().rev()) {
        for t in [0., 0.25, 0.5, 0.75, 1.] {
            assert!(transform(l.eval(t)).distance(r.eval(1. - t)) < 1e-9);
        }
    }
}

#[test]
fn corners_separate_open_runs_inside_one_fillable_path() {
    let p = [
        Pt(1200, 4700),
        Pt(1500, 3100),
        Pt(3500, 1500),
        Pt(5100, 2100),
        Pt(6200, 4700),
        Pt(3700, 6300),
    ];
    for tension in [0, 17, 78] {
        let open = cubics(&path(&p, false, tension, &[3]));
        let left = cubics(&path(&p[..=3], false, tension, &[]));
        let right = cubics(&path(&p[3..], false, tension, &[]));
        assert_eq!(open, [left.clone(), right].concat());
        let closed = path(&p, true, tension, &[0, 3]);
        assert_eq!(closed.elements().last(), Some(&PathEl::ClosePath));
        let right = cubics(&path(&[p[3], p[4], p[5], p[0]], false, tension, &[]));
        assert_eq!(cubics(&closed), [left, right].concat());
        let mut changed = p;
        changed[2] = Pt(4100, 1200);
        assert_eq!(
            &cubics(&path(&changed, true, tension, &[0, 3]))[9..],
            &cubics(&closed)[9..]
        );
    }
}

#[test]
fn adjacent_corners_are_straight_and_pickable_including_the_closing_span() {
    let p = [
        Pt(2000, 2000),
        Pt(6000, 2000),
        Pt(6000, 6000),
        Pt(2000, 6000),
    ];
    for tension in [0, 53, 99, 100] {
        let polygon = path(&p, true, tension, &[0, 1, 2, 3]);
        for i in 0..4 {
            let a = p[i];
            let b = p[(i + 1) % 4];
            let mid = Pt((a.0 + b.0) / 2, (a.1 + b.1) / 2);
            assert_eq!(nearest(&polygon, mid, 0.5), Some((i, mid)));
        }
        assert_eq!(nearest(&polygon, Pt(4000, 4000), 1800.), None);
    }
}

#[test]
fn every_corner_pattern_including_a_single_cut_across_the_seam_uses_open_runs() {
    let points = [
        Pt(1200, 3800),
        Pt(1550, 2250),
        Pt(4700, 1130),
        Pt(8000, 2600),
        Pt(6400, 6400),
        Pt(2850, 5410),
    ];
    let n = points.len();
    for mask in 1..1 << n {
        let sharp: Vec<_> = (0..n).filter(|i| mask & (1 << i) != 0).collect();
        for tension in [0, 43, 99] {
            let looped = cubics(&path(&points, true, tension, &sharp));
            assert_eq!(looped.len(), 3 * n);
            for (j, &start) in sharp.iter().enumerate() {
                let end = sharp.get(j + 1).copied().unwrap_or(sharp[0] + n);
                let run: Vec<_> = (start..=end).map(|i| points[i % n]).collect();
                if run.len() == 2 {
                    let p = point(run[0]);
                    let d = point(run[1]) - p;
                    for c in &looped[start * 3..start * 3 + 3] {
                        for q in [c.p0, c.p1, c.p2, c.p3] {
                            assert!(d.cross(q - p).abs() < 1e-7);
                        }
                    }
                } else {
                    let open = cubics(&path(&run, false, tension, &[]));
                    assert_eq!(open.len(), 3 * (end - start));
                    for (k, &c) in open.iter().enumerate() {
                        assert_eq!(
                            c,
                            looped[(3 * start + k) % looped.len()],
                            "corners {sharp:?}, span {start}..{end}"
                        );
                    }
                }
            }
        }
    }
}
