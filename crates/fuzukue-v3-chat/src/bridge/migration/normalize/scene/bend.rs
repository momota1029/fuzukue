//! TikZ's relative bend is measured from the directed chord. The two
//! control handles and the tip tangents stay in the picture's y-up space.
use super::{has, num, offset, value, Point};

#[derive(Clone, Copy)]
pub(super) struct Cubic(pub [Point; 4]);

impl Cubic {
    pub fn at(self, t: f64) -> Point {
        let [a, u, v, b] = self.0;
        let s = 1. - t;
        let at = |a: f64, u: f64, v: f64, b: f64| {
            s * s * s * a + 3. * s * s * t * u + 3. * s * t * t * v + t * t * t * b
        };
        (at(a.0, u.0, v.0, b.0), at(a.1, u.1, v.1, b.1))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Route {
    Straight,
    Curve(Cubic),
}

pub(super) fn route(a: Point, b: Point, path: &str, to: &str) -> Option<Route> {
    let setting = |key| value(to, key).or_else(|| value(path, key));
    let enabled = |key| has(to, key) || has(path, key) || setting(key).is_some();
    let angle = |s: &str| s.trim().parse::<f64>().ok().filter(|v| v.abs() <= 3600.);
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let (out, incoming) = if enabled("bend left") || enabled("bend right") {
        let left = enabled("bend left");
        let bend = setting(if left { "bend left" } else { "bend right" })
            .filter(|v| !v.is_empty())
            .or_else(|| setting("bend angle"))
            .unwrap_or("30");
        let turn = angle(bend)? * if left { 1. } else { -1. };
        let chord = dy.atan2(dx).to_degrees();
        (chord + turn, chord + 180. - turn)
    } else if enabled("out") || enabled("in") {
        (
            angle(setting("out").unwrap_or("45"))?,
            angle(setting("in").unwrap_or("135"))?,
        )
    } else {
        return Some(Route::Straight);
    };
    // PGF's default control distance is 0.3915 times the chord length.
    let handle = |dir: f64, key| {
        let looseness = num(setting(key).or_else(|| setting("looseness")).unwrap_or("1"))?;
        if !(0.0..=10.0).contains(&looseness) {
            return None;
        }
        let len = 0.3915 * dx.hypot(dy) * looseness;
        let (y, x) = dir.to_radians().sin_cos();
        Some((x * len, y * len))
    };
    let u = offset(a, handle(out, "out looseness")?);
    let v = offset(b, handle(incoming, "in looseness")?);
    Some(Route::Curve(Cubic([a, u, v, b])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tikz_angles_are_relative_to_the_direction_of_travel() {
        let point = |a, b, opts| {
            let Route::Curve(curve) = route(a, b, "", opts).unwrap() else {
                panic!()
            };
            curve.at(0.5)
        };
        let a = (0., 0.);
        let b = (6., 0.);
        let up = point(a, b, "bend left");
        assert!((up.0 - 3.).abs() < 1e-6 && (up.1 - 0.880875).abs() < 1e-6);
        let down = point(b, a, "bend left=25");
        assert!(down.1 < -0.74 && down.1 > -0.75);
        assert!((point(a, b, "bend right=25").1 - down.1).abs() < 1e-6);
        assert!(point(a, (0., 6.), "bend left").0 < -0.88);
        assert!((point(a, b, "out=90,in=90,looseness=.5").1 - up.1).abs() < 1e-6);
        assert!(matches!(route(a, b, "", ""), Some(Route::Straight)));
        assert!(route(a, b, "", "bend right=bad").is_none());
        assert!(route(a, b, "", "in=NaN,out=0").is_none());
    }
}
