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
impl Axis {
    pub(super) fn draw(&self, curves: &[Line]) -> Option<String> {
        let mut code = format!("\\drawing({}, {}, {{\n", self.width, self.height);
        let left = 650
            + 490
                * self
                    .y
                    .labels
                    .iter()
                    .map(|l| l.chars().count() as i32)
                    .max()?;
        let right = self.width - 450 - 230 * self.x.labels.last()?.chars().count() as i32;
        let top = if self.y.label.is_some() { 1420 } else { 560 };
        let bottom = self.height - if self.x.label.is_some() { 2440 } else { 1330 };
        if right - left < 5000 || bottom - top < 3000 {
            return None;
        }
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
                "    grid_lines(tool=pen(width=20, {}), frame, {:?}, {:?})",
                ink(c),
                self.x.values,
                self.y.values
            )
            .ok()?;
        }
        writeln!(
            code,
            "    paint(pen(width=40, ink(0, 0, 0)), rect({frame}))"
        )
        .ok()?;
        writeln!(code, "    for (x, text) in [{}]:", self.x.items()).ok()?;
        writeln!(code, "        my p = at_data(frame, x, frame.low.y)").ok()?;
        writeln!(code, "        draw(line(p, offset(p, 0, -170)))").ok()?;
        writeln!(code, "        text_at(size=850, offset(p, 0, 780), text)").ok()?;
        writeln!(code, "    for (y, text) in [{}]:", self.y.items()).ok()?;
        writeln!(code, "        my p = at_data(frame, frame.low.x, y)").ok()?;
        writeln!(code, "        draw(line(p, offset(p, 170, 0)))").ok()?;
        writeln!(
            code,
            "        text_at(align=\"end\", size=850, offset(p, -330, 0), text)"
        )
        .ok()?;
        if let Some(label) = &self.x.label {
            writeln!(
                code,
                "    text_at(pt({}, {}), \"{label}\")",
                (left + right) / 2,
                self.height - 525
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
