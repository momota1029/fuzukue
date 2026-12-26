//! Map a drag on a plotted stroke to a single shared coefficient. The
//! initial point and scale stay fixed for a whole gesture, including when
//! the coefficient drives several rows or changes the period of a wave.
use super::{expr::number_at, field_value, Equation, Expr, Graph};
use std::ops::Range;

type Pair = [f64; 2];
const NAMES: [char; 3] = ['a', 'b', 'c'];

pub(crate) struct Binding {
    pub field: usize,
    pub value: f64,
    pub range: Range<usize>,
    pub replacement: String,
}

impl Graph {
    pub fn uses_field(&self, row: usize, field: usize) -> bool {
        self.rows
            .get(row)
            .zip(NAMES.get(field))
            .is_some_and(|(eq, &name)| eq.uses(name))
    }

    pub fn fix_field(&self, line: &str, field: usize, value: &str) -> Option<String> {
        let value = value.trim();
        if value.len() > 128
            || value.contains(['\r', '\n'])
            || super::scalar(value)? != *self.params.get(field)?
        {
            return None;
        }
        super::expr::substitute(line, NAMES[field], value)
    }

    // A comparison is an ordinary extra row. Avoid making indistinguishable
    // copies when the button is pressed twice before moving the original.
    pub fn comparison_ink(&self, first: u32, fixed: &str) -> Option<u32> {
        if self.rows.len() >= super::COLORS.len()
            || self.rows.contains(&Equation::parse(fixed).ok()?)
        {
            return None;
        }
        super::COLORS
            .into_iter()
            .find(|&color| color != first && self.extra.iter().all(|other| other.color != color))
    }

    // Inserting a parameter must not change the meaning of any other row.
    pub fn unused_parameter(&self) -> Option<usize> {
        NAMES
            .iter()
            .position(|&name| self.rows.iter().all(|eq| !eq.uses(name)))
    }

    pub fn bind_number(&self, line: &str, selection: Range<usize>) -> Option<Binding> {
        let field = self.unused_parameter()?;
        let (range, value) = number_at(line, selection)?;
        if !field_value(value) {
            return None;
        }
        let mut replacement = NAMES[field].to_string();
        // Keep the expression readable and avoid turning 2sin(x) into asin(x).
        if line[..range.start].ends_with(char::is_alphabetic) {
            replacement.insert(0, ' ');
        }
        if line[range.end..].starts_with(char::is_alphabetic) {
            replacement.push(' ');
        }
        let mut next = line.to_string();
        next.replace_range(range.clone(), &replacement);
        // This also rejects the constant bounds of a parametric interval.
        Equation::parse(&next).ok()?;
        Some(Binding {
            field,
            value,
            range,
            replacement,
        })
    }
}

impl Equation {
    fn uses(&self, name: char) -> bool {
        match self {
            Self::Y(e) | Self::X(e) => e.degree(name) > 0,
            Self::Parametric { x, y, .. } => x.degree(name) > 0 || y.degree(name) > 0,
        }
    }
}

struct Phase<'a> {
    inner: &'a Expr,
    divisor: Option<&'a Expr>,
}

impl Expr {
    // Structural test for independence (0) or an affine occurrence (1).
    // Higher powers and unknown nonlinear dependence both return 2.
    fn degree(&self, v: char) -> u8 {
        match self {
            Self::Number(_) => 0,
            Self::Variable(u) => u8::from(*u == v),
            Self::Neg(a) => a.degree(v),
            Self::Apply(_, a) => 2 * u8::from(a.degree(v) > 0),
            Self::Binary(op, a, b) => {
                let (i, j) = (a.degree(v), b.degree(v));
                match op {
                    '+' | '-' => i.max(j),
                    '*' => (i + j).min(2),
                    '/' if j == 0 => i,
                    _ if i == 0 && j == 0 => 0,
                    _ => 2,
                }
            }
        }
    }

    // A drag along the independent axis must preserve the entire argument
    // of the outer function. Reject extra occurrences such as sin(b*x)+x.
    fn phase(&self, var: char, param: char) -> Option<Phase<'_>> {
        if self.degree(var) == 1 && self.degree(param) == 1 {
            return Some(Phase {
                inner: self,
                divisor: None,
            });
        }
        match self {
            Self::Neg(e) | Self::Apply(_, e) => e.phase(var, param),
            // A period written as sin(2π x / b). Keep the denominator
            // independent of x so we can guard its zero during the drag.
            Self::Binary('/', a, b)
                if a.degree(var) == 1
                    && a.degree(param) <= 1
                    && b.degree(var) == 0
                    && b.degree(param) == 1 =>
            {
                Some(Phase {
                    inner: a,
                    divisor: Some(b),
                })
            }
            Self::Binary(_, a, b) if a.degree(var) == 0 && a.degree(param) == 0 => {
                b.phase(var, param)
            }
            Self::Binary(_, a, b) if b.degree(var) == 0 && b.degree(param) == 0 => {
                a.phase(var, param)
            }
            _ => None,
        }
    }
}

/// A handle constrained to a line in screen space. 'rate' is the motion
/// in pixels per unit of the coefficient at the initial position.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Grip {
    pub row: usize,
    pub field: usize,
    pub origin: f64,
    pub at: Pair,
    pub used: bool,
    pixels: Pair,
    rate: Pair,
    bend: f64,
    divisor_rate: f64,
}

impl Graph {
    pub fn grip(
        &self,
        field: usize,
        preferred: usize,
        cursor: Pair,
        pixels: Pair,
        radius: f64,
    ) -> Option<Grip> {
        let &name = NAMES.get(field)?;
        if !pixels.iter().all(|&v| v > 0. && v.is_finite()) {
            return None;
        }
        let (row, domain) = self.pick(cursor, pixels, radius, Some(preferred))?;
        let eq = &self.rows[row];
        let t = self.project(eq, cursor, pixels, domain);
        let at = self.position(eq.point(t, self.params))?;
        let [x0, x1, y0, y1] = self.limits.0;
        let mut handle = Grip {
            row,
            field,
            origin: self.params[field],
            at,
            pixels,
            used: eq.uses(name),
            rate: [0.; 2],
            bend: 0.,
            divisor_rate: 0.,
        };
        if !handle.used {
            return Some(handle);
        }

        let mut zero = self.params;
        let mut one = self.params;
        zero[field] = 0.;
        one[field] = 1.;
        let affine = match eq {
            Equation::Y(e) | Equation::X(e) => e.degree(name) <= 1,
            Equation::Parametric { x, y, .. } => x.degree(name) <= 1 && y.degree(name) <= 1,
        };
        let mut slope = [0.; 2];
        if affine {
            let a = eq.point(t, zero);
            let b = eq.point(t, one);
            slope = [b[0] - a[0], b[1] - a[1]];
        } else {
            let (axis, phase) = match eq {
                Equation::Y(e) => (0, e.phase('x', name)),
                Equation::X(e) => (1, e.phase('y', name)),
                _ => (0, None),
            };
            // For sin(b*x), (x-b)^2 or 1/(x-b), move along the input axis
            // while keeping the phase fixed. With its bilinear term D*x*b,
            // the displacement is -phase_b * db / (phase_x + D * db).
            if let Some(Phase { inner: e, divisor }) = phase {
                let dt = e.eval(1., self.params) - e.eval(0., self.params);
                let mut dp = e.eval(t, one) - e.eval(t, zero);
                if let Some(q) = divisor {
                    // e/q stays constant iff e - (e₀/q₀) q stays zero.
                    handle.divisor_rate =
                        (q.eval(t, one) - q.eval(t, zero)) / q.eval(t, self.params);
                    dp -= e.eval(t, self.params) * handle.divisor_rate;
                }
                let d = (e.eval(1., one) - e.eval(0., one)) - (e.eval(1., zero) - e.eval(0., zero));
                if dt != 0. {
                    slope[axis] = -dp / dt;
                    handle.bend = d / dt;
                }
            }
        }
        handle.rate = [
            slope[0] * pixels[0] * 0.8 / (x1 - x0),
            slope[1] * pixels[1] * 0.8 / (y0 - y1),
        ];
        Some(handle)
    }
}

impl Grip {
    /// Unit vector of the motion guide, in screen pixels. Avoid very
    /// large coefficient changes near a node or the center of a scale.
    pub fn direction(self) -> Option<Pair> {
        let length = self.rate[0].hypot(self.rate[1]);
        (length.is_finite()
            && length * self.origin.abs().max(1.) >= 1.
            && self.bend.is_finite()
            && self.divisor_rate.is_finite())
        .then(|| self.rate.map(|v| v / length))
    }

    pub fn position(self, value: f64) -> Pair {
        let dp = value - self.origin;
        if dp == 0. {
            return self.at;
        }
        let delta = dp / (1. + self.bend * dp);
        [0, 1].map(|i| self.at[i] + self.rate[i] * delta / self.pixels[i])
    }

    /// Project the displacement in pixels onto the handle's line, then
    /// invert the phase relation. All results are relative to mouse-down.
    pub fn pull(self, offset: Pair, snap: bool) -> Option<f64> {
        let dir = self.direction()?;
        let speed = self.rate[0].hypot(self.rate[1]);
        let motion = offset[0] * self.pixels[0] * dir[0] + offset[1] * self.pixels[1] * dir[1];
        if motion.abs() < 0.5 {
            return Some(self.origin);
        }
        let mut delta = motion / speed;
        // Stop at the boundary of the paper instead of losing the handle.
        for i in 0..2 {
            let step = self.rate[i] / self.pixels[i];
            if step != 0. {
                let a = (0.1 - self.at[i]) / step;
                let b = (0.9 - self.at[i]) / step;
                delta = delta.clamp(a.min(b), a.max(b));
            }
        }
        let factor = 1. - self.bend * delta;
        if factor <= 0. || !factor.is_finite() {
            return None;
        }
        let change = delta / factor;
        if 1. + self.divisor_rate * change <= 1e-12 {
            return None;
        }
        let n = (self.origin + change).clamp(-10_000., 10_000.);
        // Keep simple decimals at normal scales and subpixel accuracy when
        // zoomed. Shift always snaps to tenths, independent of the viewport.
        let places = if snap {
            1.
        } else {
            (speed * factor * factor * 10.)
                .log10()
                .ceil()
                .clamp(2., 12.)
        };
        let scale = 10f64.powi(places as i32);
        let allowed = |v| {
            field_value(v)
                && 1. + self.bend * (v - self.origin) > 0.
                && 1. + self.divisor_rate * (v - self.origin) > 1e-12
                && self
                    .position(v)
                    .iter()
                    .all(|&u| (0.099999..=0.900001).contains(&u))
        };
        let mut value = (n * scale).round() / scale;
        if !allowed(value) {
            // Rounding a clamped coordinate outwards can put the point
            // off the page. Take the nearest step still on this side.
            value = if n > self.origin {
                ((n * scale).floor() / scale).max(self.origin)
            } else {
                ((n * scale).ceil() / scale).min(self.origin)
            };
        }
        allowed(value).then_some(if value == 0. { 0. } else { value })
    }
}
