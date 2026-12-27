use super::{Axis, Color, Data, Line, Ticks};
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

    fn plot(&self, intervals: usize) -> String {
        let item = match &self.data {
            Data::Function(f) => format!("graph(frame, {intervals}, \\x -> {})", f.render()),
            Data::Points(points) => {
                let items = points
                    .iter()
                    .map(|(x, y)| format!("pt({x}, {y})"))
                    .collect::<Vec<_>>()
                    .join(", ");
                if let Some(radius) = self.dots {
                    return format!(
                        "scatter(radius={radius}, color={}, frame, [{items}])",
                        ink(self.color)
                    );
                }
                format!("series(frame, [{items}])")
            }
        };
        format!("paint({}, {item})", self.pen())
    }
}
impl Ticks {
    fn items(&self) -> String {
        self.values
            .iter()
            .zip(&self.labels)
            .map(|(v, l)| format!("({v:?}, \"{l}\")"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

// The drawing shaper checks glyph advances against the canvas before
// placing it. In a Japanese face even π is a full em. Reserve space
// for the glyphs outside the frame without shrinking the plotted data.
fn label_span(text: &str) -> i32 {
    text.chars()
        .map(|c| match c {
            '0'..='9' => 560,
            ' ' | '.' | ',' | ':' | '!' | 'i' | 'l' => 360,
            'm' | 'w' | 'M' | 'W' => 1060,
            'a'..='z' | '-' | '/' => 660,
            _ => 1020,
        })
        .sum()
}

impl Axis {
    pub(super) fn margins(&self, radius: i32) -> Option<(i32, i32)> {
        let mut left = 360
            + if self.y.label.is_some() { 1650 } else { 0 }
            + self.y.labels.iter().map(|l| label_span(l)).max()?;
        let (x0, x1) = (self.min.0, self.max.0);
        let mut outside = radius;
        for (value, text) in self.x.values.iter().zip(&self.x.labels) {
            let pos = ((value - x0) * f64::from(self.width) / (x1 - x0)).round() as i32;
            let half = label_span(text) / 2;
            left = left.max(half - pos);
            outside = outside.max(half + pos - self.width);
        }
        if let Some(label) = &self.x.label {
            let extra = (label_span(label) - self.width + 1) / 2;
            left = left.max(extra);
            outside = outside.max(extra);
        }
        if let Some(label) = &self.y.label {
            outside = outside.max(label_span(label) - self.width);
        }
        Some((left.max(radius), outside))
    }

    pub(super) fn draw(&self, curves: &[Line]) -> Option<String> {
        // A dot may be centred on an endpoint. The plot rectangle and
        // each series also need room for half their stroke outside it.
        let radius = curves
            .iter()
            .map(|c| c.dots.unwrap_or((c.width + 1) / 2))
            .max()?
            .max((self.pt * 0.2).ceil() as i32);
        let (left, outside) = self.margins(radius)?;
        let right = left + self.width;
        let width = right + outside;
        let top = if self.y.label.is_some() {
            1420
        } else {
            560.max(radius)
        };
        let bottom = top + self.height;
        let height = bottom + if self.x.label.is_some() { 2950 } else { 1350 };
        let mut code = format!("\\drawing({width}, {height}, {{\n");
        let frame = format!("pt({left}, {top}), pt({right}, {bottom})");
        let ((x0, y0), (x1, y1)) = (self.min, self.max);
        writeln!(
            code,
            "    my frame = plot_area({frame}, pt({x0}, {y0}), pt({x1}, {y1}))"
        )
        .ok()?;
        if let Some(c) = self.grid {
            writeln!(
                code,
                "    grid_lines(tool=pen(width={:.0}, {}), frame, {:?}, {:?})",
                self.pt * 0.2,
                ink(c),
                self.x.values,
                self.y.values
            )
            .ok()?;
        }
        writeln!(
            code,
            "    paint(pen(width={:.0}, ink(0, 0, 0)), rect({frame}))",
            self.pt * 0.4
        )
        .ok()?;
        let tick = (self.pt * 72.27 * 0.15 / 2.54).round() as i32;
        writeln!(
            code,
            "    my tick = pen(width={:.0}, ink(128, 128, 128))",
            self.pt * 0.2
        )
        .ok()?;
        writeln!(code, "    for (x, text) in [{}]:", self.x.items()).ok()?;
        writeln!(code, "        my p = at_data(frame, x, frame.low.y)").ok()?;
        writeln!(code, "        paint(tick, line(p, offset(p, 0, -{tick})))").ok()?;
        writeln!(code, "        my q = at_data(frame, x, frame.high.y)").ok()?;
        writeln!(code, "        paint(tick, line(q, offset(q, 0, {tick})))").ok()?;
        writeln!(code, "        text_at(size=990, offset(p, 0, 735), text)").ok()?;
        writeln!(code, "    for (y, text) in [{}]:", self.y.items()).ok()?;
        writeln!(code, "        my p = at_data(frame, frame.low.x, y)").ok()?;
        writeln!(code, "        paint(tick, line(p, offset(p, {tick}, 0)))").ok()?;
        writeln!(code, "        my q = at_data(frame, frame.high.x, y)").ok()?;
        writeln!(code, "        paint(tick, line(q, offset(q, -{tick}, 0)))").ok()?;
        writeln!(
            code,
            "        text_at(align=\"end\", size=990, offset(p, -330, 0), text)"
        )
        .ok()?;
        if let Some(label) = &self.x.label {
            writeln!(
                code,
                "    text_at(pt({}, {}), \"{label}\")",
                (left + right) / 2,
                height - 525
            )
            .ok()?;
        }
        if let Some(label) = &self.y.label {
            writeln!(
                code,
                "    text_at(align=\"start\", pt({left}, 560), \"{label}\")"
            )
            .ok()?;
        }
        // PGF uses degrees unless the argument was explicitly converted
        // from radians. Keep the unit conversion outside the author's formula.
        let plots: Vec<_> = curves.iter().map(|c| c.plot(self.samples - 1)).collect();
        for func in ["cos", "sin"] {
            if plots.iter().any(|s| s.contains(&format!("{func}_rad("))) {
                writeln!(
                    code,
                    "    my {func}_rad(x: float) = {func}_deg(x * 57.29577951308232)"
                )
                .ok()?;
            }
        }
        for plot in plots {
            writeln!(code, "    {plot}").ok()?;
        }
        let legend: Vec<_> = curves
            .iter()
            .filter_map(|line| Some((line, line.label.as_ref()?)))
            .collect();
        if !legend.is_empty() {
            let size = self.legend.size;
            let width = 2900
                + legend
                    .iter()
                    .map(|(_, s)| {
                        s.chars()
                            .map(|c| if c.is_ascii() { size * 6 / 10 } else { size })
                            .sum::<i32>()
                    })
                    .max()?;
            let height = 250 + (size + 280) * legend.len() as i32;
            let (fx, fy) = self.legend.corner;
            let x = left + (f64::from(right - left) * fx).round() as i32
                - if self.legend.west { 0 } else { width };
            let y = bottom - (f64::from(bottom - top) * fy).round() as i32;
            if x < left || x + width > right || y < top || y + height > bottom {
                return None;
            }
            writeln!(
                code,
                "    fill(ink(255, 255, 255), rect(pt({x}, {y}), pt({}, {})))",
                x + width,
                y + height
            )
            .ok()?;
            for (i, (line, text)) in legend.iter().enumerate() {
                let y = y + 125 + (size + 280) * (2 * i as i32 + 1) / 2;
                if let Some(radius) = line.dots {
                    writeln!(
                        code,
                        "    fill({}, circle(pt({}, {y}), {radius}))",
                        ink(line.color),
                        x + 1200
                    )
                    .ok()?;
                } else {
                    writeln!(
                        code,
                        "    paint({}, line(pt({}, {y}), pt({}, {y})))",
                        line.pen(),
                        x + 240,
                        x + 2100
                    )
                    .ok()?;
                }
                writeln!(
                    code,
                    "    text_at(align=\"start\", size={size}, pt({}, {y}), \"{text}\")",
                    x + 2500
                )
                .ok()?;
            }
        }
        code.push_str("})");
        Some(code)
    }
}
