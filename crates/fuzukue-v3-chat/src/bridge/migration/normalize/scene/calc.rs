//! Small, bounded numeric subset for literal coordinates and parametric paths.
use super::{group, loops::fields, num, option, Point, Scene};
type Segment<'a> = (super::Cubic, Option<(&'a str, &'a str)>, &'a str);

struct Expression<'a> {
    rest: &'a str,
    x: Option<f64>,
}
impl Expression<'_> {
    fn take(&mut self, s: &str) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(rest) = self.rest.strip_prefix(s) {
            self.rest = rest;
            true
        } else {
            false
        }
    }
    fn sum(&mut self, d: u8) -> Option<f64> {
        let mut a = self.product(d)?;
        loop {
            if self.take("+") {
                a += self.product(d)?
            } else if self.take("-") {
                a -= self.product(d)?
            } else {
                return Some(a);
            }
        }
    }
    fn product(&mut self, d: u8) -> Option<f64> {
        let mut a = self.term(d)?;
        loop {
            if self.take("*") {
                a *= self.term(d)?
            } else if self.take("/") {
                a /= self.term(d)?
            } else {
                return Some(a);
            }
            if !a.is_finite() {
                return None;
            }
        }
    }
    fn term(&mut self, d: u8) -> Option<f64> {
        if d > 12 {
            return None;
        }
        if self.take("-") {
            return Some(-self.term(d + 1)?);
        }
        if self.take("+") {
            return self.term(d + 1);
        }
        if self.take(r"\x") {
            return self.x;
        }
        if self.take("{") {
            let a = self.sum(d + 1)?;
            return self.take("}").then_some(a);
        }
        let exp = self.take("exp");
        let sqrt = !exp && self.take("sqrt");
        if self.take("(") {
            let a = self.sum(d + 1)?;
            if !self.take(")") {
                return None;
            }
            let a = if exp {
                a.exp()
            } else if sqrt {
                a.sqrt()
            } else {
                a
            };
            return a.is_finite().then_some(a);
        }
        if exp || sqrt {
            return None;
        }
        let n = self
            .rest
            .bytes()
            .take_while(|b| b.is_ascii_digit() || *b == b'.')
            .count();
        let a = num(&self.rest[..n])?;
        self.rest = &self.rest[n..];
        Some(a)
    }
}

pub(super) fn eval(s: &str, x: Option<f64>) -> Option<f64> {
    if s.len() > 160 || !s.is_ascii() {
        return None;
    }
    let mut expr = Expression { rest: s, x };
    let n = expr.sum(0)?;
    (expr.rest.trim().is_empty() && n.abs() <= 100.).then_some(n)
}

pub(super) fn assignment(s: &str) -> Option<f64> {
    let Some(parts) = s
        .strip_prefix("ifthenelse(")
        .and_then(|t| t.strip_suffix(')'))
    else {
        return eval(s, None);
    };
    let [test, a, b]: [&str; 3] = fields(parts, ',')?.try_into().ok()?;
    let mut yes = false;
    for p in test.split("||") {
        if let Some((x, y)) = p.split_once('<') {
            yes |= eval(x, None)? < eval(y, None)?
        } else if let Some((x, y)) = p.split_once('>') {
            yes |= eval(x, None)? > eval(y, None)?
        } else {
            return None;
        }
    }
    eval(if yes { a } else { b }, None)
}

impl Scene<'_> {
    pub(super) fn plot<'a>(&self, opts: &str, t: &'a str) -> Option<(Vec<Point>, &'a str)> {
        let (opts, t) = option(t).unwrap_or((opts, t));
        let (lo, hi) = super::value(opts, "domain")?.split_once(':')?;
        let (lo, hi) = (eval(lo, None)?, eval(hi, None)?);
        let samples = super::value(opts, "samples")
            .unwrap_or("50")
            .parse::<usize>()
            .ok()?
            .clamp(2, 100);
        let t = t.trim_start().strip_prefix('(')?;
        let (xf, t) = t.split_once(',')?;
        let (yf, t) = if t.starts_with('{') {
            let (yf, t) = group(t)?;
            (yf, t.trim_start().strip_prefix(')')?)
        } else {
            t.split_once(')')?
        };
        let mut path = Vec::with_capacity(samples);
        for i in 0..samples {
            let x = lo + (hi - lo) * i as f64 / (samples - 1) as f64;
            path.push((
                self.origin.0 + self.unit.0 * eval(xf, Some(x))?,
                self.origin.1 + self.unit.1 * eval(yf, Some(x))?,
            ));
        }
        Some((path, t.trim_start()))
    }

    // TikZ measures the first relative control from the start, the
    // second from the end. A midway label belongs to the curved path.
    pub(super) fn segment<'a>(&self, p: Point, s: &'a str) -> Option<Segment<'a>> {
        let controls = s
            .strip_prefix("..")?
            .trim_start()
            .strip_prefix("controls")?
            .trim_start();
        let (a, tail) = super::pair(controls.strip_prefix('+').unwrap_or(controls))?;
        let second = tail.trim_start().strip_prefix("and")?.trim_start();
        let (b, tail) = super::pair(second.strip_prefix('+').unwrap_or(second))?;
        let tail = tail.trim_start().strip_prefix("..")?.trim_start();
        let (label, tail) = if let Some(t) = tail.strip_prefix("node") {
            let (keys, t) = option(t).unwrap_or(("", t));
            let (body, t) = group(t)?;
            (Some((keys, body)), t)
        } else {
            (None, tail)
        };
        let (c, tail) = super::pair(tail)?;
        let c = self.point(c)?.0;
        let control = |arg: &str, spec: &str, base| {
            if spec.starts_with('+') {
                Some(super::offset(base, self.position(arg)?))
            } else {
                Some(self.point(arg)?.0)
            }
        };
        let curve = super::Cubic([p, control(a, controls, p)?, control(b, second, c)?, c]);
        Some((curve, label, tail.trim_start()))
    }

    pub(super) fn curve<'a>(&self, mut p: Point, mut t: &'a str) -> Option<(Vec<Point>, &'a str)> {
        let mut path = vec![p];
        while t.starts_with("..") {
            if path.len() > 128 {
                return None;
            }
            let (curve, label, tail) = self.segment(p, t)?;
            if label.is_some() {
                return None;
            }
            path.extend((1..=16).map(|i| curve.at(f64::from(i) / 16.)));
            p = curve.0[3];
            t = tail;
        }
        Some((path, t))
    }
}

#[test]
fn bounded_arithmetic() {
    assert_eq!(assignment("ifthenelse(5<6 || 5>12,3.2,5.86)"), Some(3.2));
    assert_eq!(eval(r"{4*\x/(1+3*\x)}", Some(1.)), Some(1.));
    for bad in ["sqrt(-1)", "exp(99)", "1/0", "1+", "--", r"\unrecognized"] {
        assert!(eval(bad, None).is_none())
    }
}
