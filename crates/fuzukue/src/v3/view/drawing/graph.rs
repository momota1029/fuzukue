//! Real functions and parametric curves on a Cartesian plane. The native and
//! offline editors share the expression parser, viewport, sampler and writer.
//! tools/tex-layout/graph.yu draws the same recipe in the typesetter.
#[path = "graph/expr.rs"]
mod expr;
#[path = "graph/grip.rs"]
mod grip;
#[path = "graph/sample.rs"]
mod sample;

use super::geometry::{Object, Pt, Style, Tool};
pub(super) use expr::{decimal, literal, scalar, Equation, Expr};
pub(super) use grip::Grip;
pub(super) use sample::LABEL_COLOR;

pub(super) const COLORS: [u32; 6] = [0x246ac0, 0xc34245, 0x126759, 0x824cb7, 0xd48220, 0x268b9b];
pub(super) const DEFAULT_FORMULA: &str = "y = a sin(b x) + c";
pub(super) const DEFAULT_LIMITS: Limits = Limits([-6., 6., -3., 3.]);
pub(super) const DEFAULT_PARAMS: [f64; 3] = [1.5, 1., 0.];
pub(super) const MAX_INPUT: usize = 24_576;

/// When an entire equation is selected, an insertion key acts on its
/// right-hand side. Return the caret offset in the replacement, in bytes.
pub(super) fn math_key(key: &str, selected: &str) -> Option<(String, usize)> {
    if selected.contains(['\r', '\n']) {
        return None;
    }
    let (prefix, body) = if let Some(i) = selected.find(['=', '＝']) {
        let (_, rhs) = selected.split_at(i);
        let rhs = rhs.trim_start_matches(['=', '＝']).trim_start();
        (&selected[..selected.len() - rhs.len()], rhs)
    } else {
        ("", selected)
    };
    let body = body.trim();
    let mut inner = false;
    let replacement = match key {
        "π" => format!("{prefix}π"),
        "²" if body.is_empty() => format!("{prefix}²"),
        "²" => format!("{prefix}({body})²"),
        "√" | "sin" | "cos" | "tan" | "ln" | "log" | "exp" | "abs" => {
            let name = if key == "√" { "sqrt" } else { key };
            inner = body.is_empty();
            format!("{prefix}{name}({body})")
        }
        _ => return None,
    };
    let end = replacement.len() - usize::from(inner);
    Some((replacement, end))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Problem {
    Syntax = 1,
    Number,
    Name,
    Variable,
    Complex,
    Range,
    TooMany,
    Empty,
    Parameter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Error {
    pub line: usize,
    pub column: usize,
    pub problem: Problem,
}

impl Error {
    fn global(problem: Problem) -> Self {
        Self {
            line: 0,
            column: 0,
            problem,
        }
    }
}

// Every editable value must fit back into a Yulang literal on reopening.
fn field_value(n: f64) -> bool {
    n == 0. || (1.0e-12..=10_000.).contains(&n.abs())
}

pub(super) fn interval(a: f64, b: f64) -> bool {
    field_value(a) && field_value(b) && b - a >= 0.0001
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Limits(pub [f64; 4]);

impl Limits {
    pub fn valid(self) -> bool {
        let [x0, x1, y0, y1] = self.0;
        interval(x0, x1) && interval(y0, y1)
    }

    // The plot occupies the middle 80 percent of each side. The remaining
    // space is reserved for numbers and the stroke at the boundary.
    pub fn world(self, [u, v]: [f64; 2]) -> [f64; 2] {
        let [x0, x1, y0, y1] = self.0;
        [
            x0 + (u - 0.1) / 0.8 * (x1 - x0),
            y1 - (v - 0.1) / 0.8 * (y1 - y0),
        ]
    }

    pub fn zoom(self, scale: f64, anchor: [f64; 2]) -> Self {
        let [x, y] = self.world(anchor);
        let [x0, x1, y0, y1] = self.0;
        self.adjust([
            x + (x0 - x) * scale,
            x + (x1 - x) * scale,
            y + (y0 - y) * scale,
            y + (y1 - y) * scale,
        ])
    }

    pub fn pan(self, [u, v]: [f64; 2]) -> Self {
        let [x0, x1, y0, y1] = self.0;
        let (dx, dy) = (-u * (x1 - x0) / 0.8, v * (y1 - y0) / 0.8);
        self.adjust([x0 + dx, x1 + dx, y0 + dy, y1 + dy])
    }

    // Use the drawing's aspect ratio, not the surrounding preview area.
    // Only expand an axis, so a visible curve stays on the page.
    pub fn equal_scale(self, Pt(w, h): Pt) -> Self {
        let [x0, x1, y0, y1] = self.0;
        let aspect = w as f64 / h as f64;
        let x_pad = ((y1 - y0) * aspect - (x1 - x0)).max(0.) / 2.;
        let y_pad = ((x1 - x0) / aspect - (y1 - y0)).max(0.) / 2.;
        self.adjust([x0 - x_pad, x1 + x_pad, y0 - y_pad, y1 + y_pad])
    }

    fn adjust(self, numbers: [f64; 4]) -> Self {
        let result = Self(numbers.map(|n| (n * 1.0e8).round() / 1.0e8));
        if result.valid() {
            result
        } else {
            self
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Graph {
    pub limits: Limits,
    pub params: [f64; 3],
    pub axes: bool,
    pub grid: bool,
    pub rows: Vec<Equation>,
    // The board's ink and width control the first curve.
    pub extra: Vec<Style>,
}

impl Graph {
    pub fn new(
        text: &str,
        limits: Limits,
        params: [f64; 3],
        axes: bool,
        grid: bool,
    ) -> Result<Self, Error> {
        if !limits.valid() {
            return Err(Error::global(Problem::Range));
        }
        if !params.iter().copied().all(field_value) {
            return Err(Error::global(Problem::Parameter));
        }
        if text.len() > MAX_INPUT {
            return Err(Error::global(Problem::Complex));
        }
        let mut rows = Vec::new();
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            if rows.len() >= COLORS.len() {
                return Err(Error {
                    line: i + 1,
                    column: 1,
                    problem: Problem::TooMany,
                });
            }
            let row = Equation::parse(line).map_err(|(column, problem)| Error {
                line: i + 1,
                column,
                problem,
            })?;
            rows.push(row);
        }
        if rows.is_empty() {
            return Err(Error::global(Problem::Empty));
        }
        let extra = (1..rows.len()).map(Self::default_style).collect();
        Ok(Self {
            limits,
            params,
            axes,
            grid,
            rows,
            extra,
        })
    }

    pub fn default_style(i: usize) -> Style {
        Style {
            color: COLORS[i % COLORS.len()],
            width: 80,
            fill: None,
        }
    }

    /// Build a preview only. Keep the previous value for each unreadable
    /// equation or field. Never feed this approximation to the save path.
    pub fn while_typing(&self, text: &str, limits: Limits, params: [f64; 3]) -> Self {
        let mut g = self.clone();
        if limits.valid() {
            g.limits = limits;
        }
        for (old, new) in g.params.iter_mut().zip(params) {
            if field_value(new) {
                *old = new;
            }
        }
        if text.len() <= MAX_INPUT {
            let lines = text.lines().filter(|s| !s.trim().is_empty());
            // When the number of rows changes, a partial paste can shift
            // every index. Wait until the structure is unambiguous.
            if lines.clone().count() == self.rows.len() {
                for (old, line) in g.rows.iter_mut().zip(lines) {
                    if let Ok(new) = Equation::parse(line) {
                        *old = new;
                    }
                }
            }
        }
        g
    }

    pub fn style(&self, i: usize, first: Style) -> Style {
        if i == 0 {
            first
        } else {
            self.extra[i - 1]
        }
    }

    pub fn text(&self) -> String {
        self.rows
            .iter()
            .map(Equation::text)
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn object(self, start: Pt, end: Pt, style: Style) -> Object {
        let mut object = Object::new(Tool::Graph, start, style, String::new());
        object.points[1] = end;
        object.graph = Some(Box::new(self));
        object
    }
}

#[cfg(test)]
#[path = "graph/tests.rs"]
mod tests;
