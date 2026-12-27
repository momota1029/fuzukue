//! A total, bounded subset of PGF math. Only emit expressions we can also
//! sample here to check that the entire path fits in the requested frame.
use super::scalar;
use std::ops::Range;

pub(super) enum Expr {
    X,
    Value(f64),
    Op(char, Box<Expr>, Box<Expr>),
    Call(&'static str, Box<Expr>),
}

impl Expr {
    pub fn parse(input: &str) -> Option<Self> {
        Self::read(input, None)
    }

    fn read(input: &str, literals: Option<&mut Vec<Range<usize>>>) -> Option<Self> {
        if input.len() > 512 {
            return None;
        }
        let mut parser = Parser {
            rest: input,
            remaining: 64,
            length: input.len(),
            literals,
        };
        let expr = parser.expression(0, 0)?;
        parser.rest.trim().is_empty().then_some(expr)
    }

    pub fn value(&self, x: f64) -> Option<f64> {
        let v = match self {
            Self::X => x,
            Self::Value(n) => *n,
            Self::Op(op, a, b) => {
                let (a, b) = (a.value(x)?, b.value(x)?);
                match op {
                    '+' => a + b,
                    '-' => a - b,
                    '*' => a * b,
                    '/' if b.abs() > 1e-10 => a / b,
                    _ => return None,
                }
            }
            Self::Call(kind, arg) => {
                let n = arg.value(x)?;
                match *kind {
                    "square" => n * n,
                    "exponential" if (-700.0..=700.0).contains(&n) => n.exp(),
                    "cos_deg" => n.to_radians().cos(),
                    "sin_deg" => n.to_radians().sin(),
                    "cos_rad" => n.cos(),
                    "sin_rad" => n.sin(),
                    "negate" => -n,
                    _ => return None,
                }
            }
        };
        (v.abs() <= 1e6).then_some(v)
    }

    pub fn continuous(&self) -> bool {
        match self {
            Self::X | Self::Value(_) => true,
            Self::Op('/', a, b) => matches!(**b, Self::Value(n) if n != 0.) && a.continuous(),
            Self::Op(_, a, b) => a.continuous() && b.continuous(),
            Self::Call(_, arg) => arg.continuous(),
        }
    }

    pub fn render(&self) -> String {
        self.code(0)
    }
    fn code(&self, prec: u8) -> String {
        match self {
            Self::X => "x".to_owned(),
            Self::Value(n) => format!("{n:?}"),
            Self::Op(op, a, b) => {
                let p = precedence(*op);
                let s = format!("{} {op} {}", a.code(p), b.code(p + 1));
                if prec > p {
                    format!("({s})")
                } else {
                    s
                }
            }
            Self::Call("negate", a) if prec >= 4 => format!("(-{})", a.code(4)),
            Self::Call("negate", a) => format!("-{}", a.code(4)),
            Self::Call(kind, a) => format!("{kind}({})", a.render()),
        }
    }
}

// Original numeric leaves, in the same order as in render(). Exponents
// lowered to square() are operators, so they have no editable number here.
pub(in super::super::super) struct Curve {
    pub code: String,
    literals: Vec<Range<usize>>,
}

impl Curve {
    pub fn read(raw: &str) -> Option<Self> {
        let mut literals = vec![];
        let code = Expr::read(raw, Some(&mut literals))?.render();
        Some(Self { code, literals })
    }

    pub fn edits(&self, raw: &str, mut target: &str) -> Option<Vec<(Range<usize>, String)>> {
        let mut changes = vec![];
        let mut printed = self.code.as_str();
        for range in &self.literals {
            let input = &raw[range.clone()];
            let old = if input == "pi" {
                std::f64::consts::PI
            } else {
                scalar(input)?
            };
            let original = format!("{old:?}");
            let (prefix, tail) = printed.split_once(&original)?;
            target = target.strip_prefix(prefix)?;
            printed = tail;
            if let Some(rest) = target.strip_prefix(&original) {
                if !rest.starts_with(|c: char| c.is_ascii_digit()) {
                    target = rest;
                    continue;
                }
            }
            if input == "pi" {
                return None;
            }
            let n = target
                .bytes()
                .take_while(|b| b.is_ascii_digit() || *b == b'.')
                .count();
            let number = scalar(&target[..n])?;
            changes.push((range.clone(), number.to_string()));
            target = &target[n..];
        }
        (target == printed && !changes.is_empty()).then_some(changes)
    }
}

struct Parser<'a, 'b> {
    rest: &'a str,
    remaining: u8,
    length: usize,
    literals: Option<&'b mut Vec<Range<usize>>>,
}

fn precedence(op: char) -> u8 {
    match op {
        '+' | '-' => 1,
        '*' | '/' => 2,
        '^' => 3,
        _ => 0,
    }
}

impl Parser<'_, '_> {
    fn record(&mut self, n: usize) {
        if let Some(literals) = &mut self.literals {
            let start = self.length - self.rest.len();
            literals.push(start..start + n);
        }
    }

    fn expression(&mut self, minimum: u8, depth: u8) -> Option<Expr> {
        if depth >= 20 {
            return None;
        }
        self.remaining = self.remaining.checked_sub(1)?;
        self.rest = self.rest.trim_start();
        let mut expr = if let Some(t) = self.rest.strip_prefix('-') {
            self.rest = t;
            Expr::Call("negate", Box::new(self.expression(3, depth + 1)?))
        } else if self.rest.starts_with('(') {
            self.group(depth)?
        } else if self.rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let n = self
                .rest
                .bytes()
                .take_while(u8::is_ascii_alphabetic)
                .count();
            let (word, rest) = self.rest.split_at(n);
            if word == "pi" {
                self.record(n);
            }
            self.rest = rest.trim_start();
            match word {
                "x" => Expr::X,
                "pi" => Expr::Value(std::f64::consts::PI),
                "exp" => Expr::Call("exponential", Box::new(self.group(depth)?)),
                "sin" | "cos" => {
                    self.rest = self.rest.strip_prefix('(')?.trim_start();
                    let (arg, radians) = if let Some(t) = self.rest.strip_prefix("deg") {
                        self.rest = t;
                        (self.group(depth)?, true)
                    } else {
                        (self.expression(0, depth + 1)?, false)
                    };
                    self.rest = self.rest.trim_start().strip_prefix(')')?;
                    let name = match (word, radians) {
                        ("sin", true) => "sin_rad",
                        ("sin", false) => "sin_deg",
                        (_, true) => "cos_rad",
                        _ => "cos_deg",
                    };
                    Expr::Call(name, Box::new(arg))
                }
                _ => return None,
            }
        } else {
            let n = self
                .rest
                .bytes()
                .take_while(|b| b.is_ascii_digit() || *b == b'.')
                .count();
            let (num, rest) = self.rest.split_at(n);
            self.record(n);
            self.rest = rest;
            Expr::Value(scalar(num)?)
        };
        loop {
            self.rest = self.rest.trim_start();
            let Some(op) = self.rest.chars().next() else {
                break;
            };
            let prec = precedence(op);
            if prec == 0 || prec < minimum {
                break;
            }
            self.rest = &self.rest[1..];
            expr = if op == '^' {
                self.rest = self.rest.trim_start().strip_prefix('2')?.trim_start();
                if self.rest.starts_with('^') {
                    return None;
                }
                Expr::Call("square", Box::new(expr))
            } else {
                Expr::Op(
                    op,
                    Box::new(expr),
                    Box::new(self.expression(prec + 1, depth + 1)?),
                )
            };
        }
        Some(expr)
    }
    fn group(&mut self, depth: u8) -> Option<Expr> {
        self.rest = self.rest.trim_start().strip_prefix('(')?;
        let value = self.expression(0, depth + 1)?;
        self.rest = self.rest.trim_start().strip_prefix(')')?;
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::Expr;

    #[test]
    fn trigonometric_arguments_preserve_degrees_and_radians() {
        let curve = Expr::parse("exp(-10*(1-cos(deg(x - 0.5)))^2)").unwrap();
        assert_eq!(curve.value(0.5), Some(1.));
        assert_eq!(
            curve.render(),
            "exponential(-10.0 * square(1.0 - cos_rad(x - 0.5)))"
        );
        let s = Expr::parse("sin(x)+cos(2*x)").unwrap();
        assert_eq!(s.render(), "sin_deg(x) + cos_deg(2.0 * x)");
        assert!(s.value(90.).unwrap().abs() < 1e-12);
        assert_eq!(
            Expr::parse("1/(2*(x+3))").unwrap().render(),
            "1.0 / (2.0 * (x + 3.0))"
        );
    }

    #[test]
    fn unsupported_or_unbounded_expressions_are_not_code() {
        for input in [
            "x^20",
            "x^2^2",
            "x; quit",
            r"\value{a}",
            "nan",
            "x + ",
            "cos(deg(x)+10)",
            "x@2",
            &"-".repeat(64),
        ] {
            assert!(Expr::parse(input).is_none(), "{input}");
        }
        for input in ["1 / x", "exp(900)"] {
            assert!(Expr::parse(input).unwrap().value(0.).is_none());
        }
    }
}
