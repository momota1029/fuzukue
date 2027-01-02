//! Native sketch calls. Keep the input coordinate system, explicit units,
//! and the user's text. Only the renderer works with encoded paths.
use super::super::{Document, Result};
use super::{nodes::Label, Color};
pub(super) type Point = [f64; 2];
pub(super) const CM: f64 = 72000.0 / 2.54;
pub(super) const PT: f64 = 72000.0 / 72.27;

pub(super) fn decimal(n: f64, scale: f64) -> String {
    // Recover short literals from a single rounded millipoint.
    for k in 0..=6 {
        let base = 10f64.powi(k);
        let v = (n * base).round() / base;
        if ((n - v) * scale).abs() <= 0.51 || k == 6 {
            return if v == 0. { "0".into() } else { v.to_string() };
        }
    }
    unreachable!()
}
pub(super) fn cm(n: i32) -> String {
    decimal(f64::from(n) / CM, CM)
}
pub(super) fn pt(n: i32) -> String {
    decimal(f64::from(n) / PT, PT)
}
fn rgb([r, g, b]: Color) -> String {
    format!("({r}, {g}, {b})")
}

#[derive(Default, Clone, Copy)]
pub(super) struct Pen {
    pub width: i32,
    pub stroke: Color,
    pub fill: Option<Color>,
    pub corner: i32,
}

pub(super) struct Call {
    name: &'static str,
    options: Vec<String>,
}

impl Call {
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            options: vec![],
        }
    }
    pub fn option(&mut self, key: &str, value: impl std::fmt::Display) {
        self.options.push(format!("{key}={value}"));
    }
    pub fn string(&mut self, key: &str, value: &str) {
        // All symbolic names are supplied by the parser's closed sets.
        self.option(key, format!("\"{value}\""));
    }
    pub fn flag(&mut self, key: &str, yes: bool) {
        if yes {
            self.option(key, true);
        }
    }
    pub fn paint(&mut self, pen: Pen, borderless_default: bool) {
        if pen.width != if borderless_default { 0 } else { 399 } {
            self.option("width", pt(pen.width));
        }
        if pen.stroke != [0; 3] {
            self.option("stroke", rgb(pen.stroke));
        }
        if let Some(c) = pen.fill {
            self.option("fill", rgb(c));
        }
        if pen.corner != 0 {
            self.option("corner", pt(pen.corner));
        }
    }
    pub fn finish(mut self, args: impl Into<String>) -> String {
        let args = args.into();
        if !args.is_empty() {
            self.options.push(args);
        }
        if self.options.is_empty() {
            format!("\\{}", self.name)
        } else {
            format!("\\{}({})", self.name, self.options.join(", "))
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Axes {
    pub units: Point,
    pub frame: Option<Point>,
}
impl Axes {
    pub fn new(units: Point) -> Self {
        Self { units, frame: None }
    }
    pub fn at(self, [x, y]: Point) -> String {
        let h = self.frame.map_or(0., |p| p[1]);
        self.pair([x, h - y])
    }
    pub fn pair(self, [x, y]: Point) -> String {
        let value = |n: f64, k: usize| decimal(n / self.units[k], self.units[k]);
        format!("({}, {})", value(x, 0), value(y, 1))
    }
    pub fn points(self, p: &[Point]) -> String {
        let list = p.iter().map(|&v| self.at(v)).collect::<Vec<_>>();
        // Parenthesize list arguments to distinguish a value from the
        // body of a Yumark command.
        format!("([{}])", list.join(", "))
    }
    pub fn shape(self, mut call: Call, p: &[Point], pen: Pen) -> String {
        call.paint(pen, false);
        call.finish(p.iter().map(|&v| self.at(v)).collect::<Vec<_>>().join(", "))
    }
    fn begin(self, scale: f64, left: bool) -> String {
        let mut call = Call::new("sketch");
        if left {
            call.string("align", "left");
        }
        let [x, y] = self.units;
        let common = [("bp", 1000.), ("pt", PT), ("mm", CM / 10.)]
            .into_iter()
            .find(|&(_, k)| (x - k).abs() < 1e-6 && (y - k).abs() < 1e-6);
        if let Some((unit, _)) = common {
            call.string("unit", unit);
        } else {
            // Preserve 0.8pt as a unit. Rounding its value in cm to a
            // millipoint *per unit* drifts visibly over a long picture.
            let mut k = CM;
            if self.frame.is_some() && x == y {
                for (unit, base) in [("pt", PT), ("bp", 1000.), ("mm", CM / 10.)] {
                    if (x / base * 1000. - (x / base * 1000.).round()).abs() < 1e-7 {
                        k = base;
                        call.string("unit", unit);
                        break;
                    }
                }
            }
            for (key, v) in [("x", x), ("y", y)] {
                let s = decimal(v / k, k * 1000.);
                if s != "1" {
                    call.option(key, s);
                }
            }
        }
        if scale != 1. {
            call.option("scale", decimal(scale, 2_000_000.));
        }
        if let Some(size) = self.frame {
            call.option("canvas", self.pair(size));
        }
        call.finish("") + "{"
    }
}

pub(super) enum Position {
    Pin(Point, &'static str, f64),
    Relative(usize, &'static str, [i32; 2]),
    Along(usize, &'static str),
}

pub(crate) struct Graph {
    pub(super) axes: Axes,
    pub(super) labels: Vec<Label>,
    pub(super) paths: Vec<String>,
}
impl Graph {
    pub(crate) fn write(self, doc: &mut Document, depth: usize, scale: f64) -> Result<()> {
        doc.paragraph();
        doc.emit(self.axes.begin(scale, doc.pane.is_some() && !doc.centered));
        let prior = doc.body_face;
        for path in self.paths {
            doc.paragraph();
            doc.emit(path);
        }
        for node in self.labels {
            let (mut call, arg, single) = match node.pos {
                Position::Pin(p, side, angle) => {
                    let single = node.lines.len() == 1;
                    let mut c = Call::new(if single { "pin" } else { "block_at" });
                    if side != "center" {
                        c.string("side", side);
                    }
                    if angle.abs() >= 0.0005 {
                        c.option("turn", decimal(angle, 1000.));
                    }
                    (c, self.axes.at(p), single)
                }
                Position::Relative(i, side, [x, y]) => {
                    let mut c = Call::new("next_to");
                    if side != "right" {
                        c.string("side", side);
                    }
                    if side.contains(' ') {
                        c.option("gap_x", cm(x));
                    }
                    let gap = cm(if matches!(side, "left" | "right") {
                        x
                    } else {
                        y
                    });
                    if gap != "1" {
                        c.option("gap", gap);
                    }
                    (c, (i + 1).to_string(), false)
                }
                Position::Along(i, side) => {
                    let mut c = Call::new("on_connector");
                    if side != "above" {
                        c.string("side", side);
                    }
                    (c, (i + 1).to_string(), false)
                }
            };
            call.flag("circle", node.circle);
            call.paint(node.pen, !node.circle);
            call.flag("dashed", node.dashed);
            for (key, n) in [
                ("min_width", node.min[0]),
                ("min_height", node.min[1]),
                ("wrap", node.wrap),
            ] {
                if n > 0 {
                    call.option(key, cm(n));
                }
            }
            if node.padding >= 0 {
                call.option("padding", pt(node.padding));
            }
            if single && node.lines[0].0 != 10 {
                call.option("size", node.lines[0].0);
            }
            doc.paragraph();
            doc.emit(call.finish(arg) + if single { "[" } else { "{" });
            for (size, gap, src) in node.lines {
                if !single {
                    let mut line = Call::new("pin_line");
                    if size != 10 {
                        line.option("size", size);
                    }
                    if gap != 0 {
                        line.option("gap", pt(gap));
                    }
                    doc.paragraph();
                    doc.emit(line.finish("") + "[");
                }
                if let Some([r, g, b]) = node.color {
                    doc.emit(format!(r"\textcolor({r},{g},{b})["));
                }
                if node.bold {
                    doc.emit(r"\strong[");
                }
                doc.render(&src, depth + 1)?;
                if doc.body_face != prior {
                    doc.set_body_face(prior);
                }
                if node.bold {
                    doc.emit("]");
                }
                if node.color.is_some() {
                    doc.emit("]");
                }
                doc.emit("]");
            }
            if !single {
                doc.paragraph();
                doc.emit("}");
            }
        }
        doc.paragraph();
        doc.emit("}");
        doc.paragraph();
        Ok(())
    }
}
