//! Keep the author's functions and data in the manuscript. The plot
//! library lays out ticks and recomputes the legend as its titles change.
use super::super::super::jsclasses::decimal;
use super::{padded, Axis, Color, Data, Line, Ticks};
use std::fmt::Write;

fn ink([r, g, b]: Color) -> String {
    format!("ink({r}, {g}, {b})")
}

impl Line {
    fn pen(&self) -> String {
        let dash = self
            .dash
            .map_or(String::new(), |(a, b)| format!("dash={a}, gap={b}, "));
        format!("pen(width={}, {dash}{})", self.width, ink(self.color))
    }

    fn plot(&self, pen: &str, span: (f64, f64)) -> String {
        let item = match &self.data {
            Data::Function {
                expr,
                domain,
                intervals,
            } => {
                if *domain == span {
                    format!("graph(frame, {intervals}, \\x -> {})", expr.render())
                } else {
                    let (lo, hi) = domain;
                    format!(
                        "graph_on(frame, {lo}, {hi}, {intervals}, \\x -> {})",
                        expr.render()
                    )
                }
            }
            Data::Points(points) => {
                let items = points
                    .iter()
                    .map(|(x, y)| format!("pt({x}, {y})"))
                    .collect::<Vec<_>>();
                let items = if items.len() <= 2 {
                    items.join(", ")
                } else {
                    let rows = items
                        .chunks(3)
                        .map(|line| line.join(", "))
                        .collect::<Vec<_>>();
                    format!("\n            {}\n        ", rows.join(",\n            "))
                };
                if let Some(radius) = self.dots {
                    return format!(
                        "scatter(radius={radius}, color={}, frame, [{items}])",
                        ink(self.color)
                    );
                }
                format!("series(frame, [{items}])")
            }
        };
        format!("paint({pen}, {item})")
    }
}

impl Ticks {
    fn axis(&self, low: f64, high: f64) -> String {
        let label = self
            .label
            .as_ref()
            .map_or(String::new(), |s| format!("label = \"{s}\", "));
        if self
            .values
            .iter()
            .zip(&self.labels)
            .all(|(v, l)| v.to_string() == *l)
        {
            return format!("numeric_axis({label}{low}, {high}, {:?})", self.values);
        }
        let items = self
            .values
            .iter()
            .zip(&self.labels)
            .map(|(v, l)| format!("({v:?}, \"{l}\")"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("plot_axis({label}{low}, {high}, [{items}])")
    }
}

impl Axis {
    // Reject legends too large to place inside the requested rectangle.
    // Keep the estimate consistent with caption_width in std::mark::plot.
    fn fits(&self, labels: &[&str]) -> bool {
        let span = labels
            .iter()
            .map(|text| {
                text.chars()
                    .map(|c| match c {
                        '0'..='9' => 560,
                        ' ' | '.' | ',' | ':' | '!' | 'i' | 'l' => 360,
                        'm' | 'w' => 1050,
                        'a'..='z' | '-' | '/' => 660,
                        _ => 1050,
                    })
                    .sum::<i32>()
            })
            .max()
            .unwrap_or(0);
        let (x, y) = self.legend.corner;
        let size = self.legend.size;
        let w = 2900. + f64::from(size * span) / 1000.;
        let h = 250 + (size + 280) * labels.len() as i32;
        w <= f64::from(self.width) * if self.legend.west { 1. - x } else { x }
            && f64::from(h) <= f64::from(self.height) * y
    }

    pub(super) fn draw(&self, curves: &[Line]) -> Option<String> {
        let bp = |n| decimal(f64::from(n) * self.em / 1000.);
        let mut code = format!(
            "\\framed_plot(width={}, height={}",
            bp(self.width),
            bp(self.height)
        );
        if (self.em - 10.).abs() > 1e-6 {
            write!(code, ", em={}", decimal(self.em)).ok()?;
        }
        if let Some(color) = self.grid {
            write!(code, ", grid=just({})", ink(color)).ok()?;
        }
        writeln!(code, ", {{").ok()?;
        let function = curves
            .iter()
            .any(|c| matches!(c.data, Data::Function { .. }));
        let x_margin = if self.auto_x && !function {
            0.
        } else {
            self.margin.0
        };
        let (left, right) = padded(self.min.0, self.max.0, x_margin);
        let (bottom, top) = padded(self.min.1, self.max.1, self.margin.1);
        writeln!(code, "    {}", self.x.axis(left, right)).ok()?;
        writeln!(code, "}}, {{").ok()?;
        writeln!(code, "    {}", self.y.axis(bottom, top)).ok()?;
        writeln!(code, "}}, {{\n    \\frame ->").ok()?;

        let mut paint = String::new();
        let mut keys = vec![];
        let mut titles = vec![];
        for (i, curve) in curves.iter().enumerate() {
            let mut tool = curve.pen();
            if let Some(text) = &curve.label {
                titles.push(text.as_str());
                let key = if let Some(radius) = curve.dots {
                    format!("dot_key({}, {radius}, \"{text}\")", ink(curve.color))
                } else {
                    let name = format!("pen{}", i + 1);
                    writeln!(paint, "        my {name} = {tool}").ok()?;
                    tool = name;
                    format!("line_key({tool}, \"{text}\")")
                };
                keys.push(key);
            }
            writeln!(paint, "        {}", curve.plot(&tool, (left, right))).ok()?;
        }
        code.push_str(&paint);
        if !keys.is_empty() {
            if !self.fits(&titles) {
                return None;
            }
            let (x, y) = self.legend.corner;
            code.push_str("        plot_legend(");
            if (x, y) != (0.98, 0.98) {
                write!(code, "at=pt({x}, {y}), ").ok()?;
            }
            if self.legend.west {
                code.push_str("left=true, ");
            }
            if self.legend.size != 800 {
                write!(code, "size={}, ", self.legend.size).ok()?;
            }
            writeln!(
                code,
                "frame, [\n            {}\n        ])",
                keys.join(",\n            ")
            )
            .ok()?;
        }
        code.push_str("})");
        Some(code)
    }
}
