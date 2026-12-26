//! Only recognize the explicit local bindings emitted by the equation sheet.
//! A general scope, a callback with effects or an extra declaration stays in
//! the manuscript's source editor.
use super::super::graph::{decimal, interval, literal, Equation, Expr, Graph, Limits, COLORS};
use super::*;

// Position, coordinate system and the three coefficients precede the
// individual series. Keep their source ranges in this same order.
pub(super) const SERIES_START: usize = 5;

/// Leave unmodified statements, including their formatting, in the
/// manuscript. Insertions and removals affect only the middle run between
/// the common prefix and suffix. The preceding separator supplies the
/// original indentation, CRLF or semicolon for newly inserted rows.
pub(super) fn edits(
    raw: &str,
    spans: &[Range<usize>],
    old: &[String],
    new: &[String],
) -> Vec<(Range<usize>, String)> {
    let mut changes = Vec::new();
    let same_count = old.len() == new.len();
    let n = if same_count { old.len() } else { SERIES_START };
    for i in 0..n {
        if old[i] != new[i] {
            changes.push((spans[i].clone(), new[i].clone()));
        }
    }
    if !same_count {
        let first = n + old[n..]
            .iter()
            .zip(&new[n..])
            .take_while(|(a, b)| a == b)
            .count();
        let last = old[first..]
            .iter()
            .rev()
            .zip(new[first..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let pos = first.min(old.len() - 1);
        let gap = &raw[spans[pos - 1].end..spans[pos].start];
        let start = spans[first - 1].end;
        let end = spans[old.len() - last - 1].end;
        let mut insert = String::new();
        for part in &new[first..new.len() - last] {
            insert.push_str(gap);
            insert.push_str(part);
        }
        changes.push((start..end, insert));
    }
    changes
}

impl Graph {
    pub(super) fn parts(&self, object: &Object) -> Vec<String> {
        let (origin, end) = object.corners();
        let [x0, x1, y0, y1] = self.limits.0.map(decimal);
        let mut parts = vec![
            format!("translate({}, {})", origin.0, origin.1),
            format!(
                "plot_frame({}, pt({x0}, {y0}), pt({x1}, {y1}), {}, {})",
                end - origin,
                self.axes,
                self.grid
            ),
        ];
        parts.extend(self.params.map(decimal));
        for (i, row) in self.rows.iter().enumerate() {
            let s = self.style(i, object.style);
            let pen = format!("pen(width={}, {})", s.width, ink(s.color));
            let (op, args) = match row {
                Equation::Y(y) => ("plot_y", format!(r"\x -> {}", y.code())),
                Equation::X(x) => ("plot_x", format!(r"\y -> {}", x.code())),
                Equation::Parametric { x, y, start, end } => (
                    "plot_xy",
                    format!(
                        r"{}, {}, \t -> pt({}, {})",
                        decimal(*start),
                        decimal(*end),
                        x.code(),
                        y.code()
                    ),
                ),
            };
            parts.push(format!("{op}(frame, {pen}, {args})"));
        }
        parts
    }

    pub(super) fn command(&self, object: &Object) -> String {
        let parts = self.parts(object);
        let mut code = format!("scope({}, {{\n        my frame = {}", parts[0], parts[1]);
        for (name, v) in ["a", "b", "c"].into_iter().zip(&parts[2..SERIES_START]) {
            let _ = write!(code, "\n        my {name} = {v}");
        }
        for row in &parts[SERIES_START..] {
            let _ = write!(code, "\n        {row}");
        }
        code.push_str("\n    })");
        code
    }
}

impl Reader<'_> {
    fn real(&mut self) -> Option<f64> {
        let s = self.0.trim_start();
        let end = s
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e')))
            .unwrap_or(s.len());
        let raw = &s[..end];
        let unsigned = raw.strip_prefix('-').unwrap_or(raw);
        if !unsigned.starts_with(|c: char| c.is_ascii_digit()) || raw.ends_with('.') {
            return None;
        }
        let n = literal(raw)?;
        self.0 = &s[end..];
        Some(n)
    }

    fn frame_point(&mut self) -> Option<[f64; 2]> {
        self.take("pt(")?;
        let x = self.real()?;
        self.take(",")?;
        let y = self.real()?;
        self.take(")")?;
        Some([x, y])
    }

    fn flag(&mut self) -> Option<bool> {
        if self.take("true").is_some() {
            Some(true)
        } else {
            self.take("false")?;
            Some(false)
        }
    }

    fn binding(&mut self, name: &str) -> Option<()> {
        self.take("my")?;
        if !self.0.starts_with(char::is_whitespace) {
            return None;
        }
        self.take(name)?;
        self.take("=")
    }

    // Ordinary spaces do not separate statements in Yulang. In particular
    // never accept a missing line break between a coefficient and a curve.
    fn next_statement(&mut self) -> Option<()> {
        let rest = self.0.trim_start();
        if let Some(after) = rest.strip_prefix(';') {
            self.0 = after;
            Some(())
        } else {
            self.0[..self.0.len() - rest.len()]
                .contains('\n')
                .then_some(())
        }
    }

    // Stop at the current argument's delimiter, never inside plot_pow(...).
    fn expression(&mut self, var: char) -> Option<Expr> {
        let mut depth = 0;
        for (n, c) in self.0.char_indices() {
            if n > 4096 {
                return None;
            }
            match c {
                ')' | ',' if depth == 0 => {
                    let e = Expr::read_yu(&self.0[..n], var)?;
                    self.0 = &self.0[n..];
                    return Some(e);
                }
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
        }
        None
    }

    fn plot_row(&mut self) -> Option<(Equation, Style)> {
        let op = if self.take("plot_y(").is_some() {
            'x'
        } else if self.take("plot_x(").is_some() {
            'y'
        } else {
            self.take("plot_xy(")?;
            't'
        };
        self.take("frame")?;
        self.take(",")?;
        self.take("pen(")?;
        self.take("width")?;
        self.take("=")?;
        let width = self.number(1..=1000)?;
        self.take(",")?;
        let color = self.ink()?;
        self.take(")")?;
        self.take(",")?;
        let eq = if op == 't' {
            let start = self.real()?;
            self.take(",")?;
            let end = self.real()?;
            if !interval(start, end) {
                return None;
            }
            self.take(",")?;
            self.take(r"\t")?;
            self.take("->")?;
            self.take("pt(")?;
            let x = self.expression(op)?;
            self.take(",")?;
            let y = self.expression(op)?;
            self.take(")")?;
            Equation::Parametric { x, y, start, end }
        } else {
            self.take(if op == 'x' { r"\x" } else { r"\y" })?;
            self.take("->")?;
            let expr = self.expression(op)?;
            if op == 'x' {
                Equation::Y(expr)
            } else {
                Equation::X(expr)
            }
        };
        self.take(")")?;
        // Both coordinates fit the same equation field. They can be valid
        // individually yet exceed its combined expression/depth budget.
        if Equation::parse(&eq.text()).ok()? != eq {
            return None;
        }
        Some((
            eq,
            Style {
                width,
                color,
                fill: None,
            },
        ))
    }

    pub(super) fn plot(&mut self, len: usize, spans: &mut Vec<Range<usize>>) -> Option<Object> {
        let at = |reader: &Self| len - reader.0.trim_start().len();
        let start = at(self);
        self.take("translate(")?;
        let dx = self.number(0..=100_000)?;
        self.take(",")?;
        let dy = self.number(0..=100_000)?;
        self.take(")")?;
        spans.push(start..len - self.0.len());
        self.take(",")?;
        self.take("{")?;
        self.binding("frame")?;
        let start = at(self);
        self.take("plot_frame(")?;
        let size = self.pt()?;
        self.take(",")?;
        let [x0, y0] = self.frame_point()?;
        self.take(",")?;
        let [x1, y1] = self.frame_point()?;
        self.take(",")?;
        let axes = self.flag()?;
        self.take(",")?;
        let grid = self.flag()?;
        self.take(")")?;
        spans.push(start..len - self.0.len());
        let mut params = [0.; 3];
        for (v, name) in params.iter_mut().zip(["a", "b", "c"]) {
            self.next_statement()?;
            self.binding(name)?;
            let start = at(self);
            *v = self.real()?;
            spans.push(start..len - self.0.len());
            if v.abs() > 10_000. {
                return None;
            }
        }
        self.next_statement()?;
        let start = at(self);
        let (first, style) = self.plot_row()?;
        spans.push(start..len - self.0.len());
        let mut graph = Graph {
            limits: Limits([x0, x1, y0, y1]),
            params,
            axes,
            grid,
            rows: vec![first],
            extra: Vec::new(),
        };
        while self.take("}").is_none() {
            if graph.rows.len() >= COLORS.len() {
                return None;
            }
            self.next_statement()?;
            let start = at(self);
            let (row, style) = self.plot_row()?;
            spans.push(start..len - self.0.len());
            graph.rows.push(row);
            graph.extra.push(style);
        }
        self.take(")")?;
        if !graph.limits.valid() || (!axes && !grid && !graph.geometry(size, style).visible) {
            return None;
        }
        let at = Pt(dx, dy);
        Some(graph.object(at, at + size, style))
    }
}
