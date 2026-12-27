//! Single linear pgfplots axes. Keep the function in the manuscript as
//! a function, so its author can change a coefficient without editing paths.
mod render;
use super::super::{fields, jsclasses::Dimensions, scene::plain_label, strip_comments, theme};
use super::{expression::Expr, group, option, pair, scalar, Point};
use theme::Color;

struct Axis {
    width: i32,
    height: i32,
    min: Point,
    max: Point,
    samples: usize,
    grid: Option<Color>,
    x: Ticks,
    y: Ticks,
    legend: Legend,
}

struct Ticks {
    label: Option<String>,
    values: Vec<f64>,
    labels: Vec<String>,
}

struct Legend {
    corner: Point,
    west: bool,
    size: i32,
}

struct Line {
    color: Color,
    width: i32,
    dash: Option<(i32, i32)>,
    dots: Option<i32>,
    data: Data,
    label: Option<String>,
}
enum Data {
    Function(Expr),
    Points(Vec<Point>),
}

fn unwrap_group(s: &str) -> Option<&str> {
    if s.starts_with('{') {
        let (body, "") = group(s)? else { return None };
        Some(body.trim())
    } else {
        Some(s)
    }
}

fn bounds(s: &str) -> Option<(f64, f64)> {
    let (a, b) = s.split_once(':')?;
    Some((scalar(a)?, scalar(b)?))
}

impl Legend {
    fn parse(s: &str) -> Option<Self> {
        let mut out = Self {
            corner: (0.98, 0.98),
            west: false,
            size: 800,
        };
        for field in fields(s, ',')? {
            let (name, value) = field.split_once('=')?;
            let value = unwrap_group(value.trim())?;
            match (name.trim(), value) {
                ("at", xy) => {
                    let (p, "") = pair(xy)? else { return None };
                    if !(0.0..=1.).contains(&p.0) || !(0.0..=1.).contains(&p.1) {
                        return None;
                    }
                    out.corner = p;
                }
                ("anchor", "north west") => out.west = true,
                ("anchor", "north east") | ("draw", "none") | ("fill", "white") => {}
                ("font", r"\footnotesize") => out.size = 760,
                ("font", r"\small") => out.size = 850,
                _ => return None,
            }
        }
        Some(out)
    }
}

impl Ticks {
    fn new(
        min: f64,
        max: f64,
        ticks: Option<&str>,
        labels: Option<&str>,
        label: Option<&str>,
    ) -> Option<Self> {
        if !(1e-5..=2000.).contains(&(max - min)) {
            return None;
        }
        let values: Vec<f64> = if let Some(list) = ticks {
            fields(list, ',')?
                .into_iter()
                .map(scalar)
                .collect::<Option<_>>()?
        } else {
            let goal = (max - min) / 6.;
            let unit = 10.0_f64.powf(goal.log10().floor());
            let step = [1., 2., 2.5, 5., 10.]
                .into_iter()
                .map(|x| x * unit)
                .find(|&x| x >= goal)?;
            let from = (min / step - 1e-9).ceil() as i64;
            let to = (max / step + 1e-9).floor() as i64;
            (from..=to)
                .map(|i| ((i as f64 * step) * 1e9).round() / 1e9)
                .collect()
        };
        if values.is_empty()
            || values.len() > 16
            || values.iter().any(|x| !(min..=max).contains(x))
            || values.windows(2).any(|w| w[0] >= w[1])
        {
            return None;
        }
        let labels = if let Some(list) = labels {
            if ticks.is_none() {
                return None;
            }
            fields(list, ',')?
                .into_iter()
                .map(plain_label)
                .collect::<Option<Vec<_>>>()?
        } else {
            values.iter().map(|x| x.to_string()).collect()
        };
        if labels.len() != values.len() {
            return None;
        }
        Some(Self {
            label: if let Some(s) = label {
                Some(plain_label(s)?)
            } else {
                None
            },
            values,
            labels,
        })
    }
}

impl Axis {
    fn parse(js: &Dimensions, preamble: &str, options: &str) -> Option<Self> {
        let mut keys = std::collections::BTreeMap::new();
        for field in fields(options, ',')? {
            if field.is_empty() {
                continue;
            }
            let (name, value) = field.split_once('=')?;
            keys.insert(name.trim(), unwrap_group(value.trim())?);
        }
        let mut take = |key| keys.remove(key);
        let em = js.em();
        let width = match take("width") {
            Some(s) => (f64::from(js.column_width(s)?) / em).round() as i32,
            None => 25000,
        };
        let height = match take("height") {
            Some(s) => (js.axis(s)? / em).round() as i32,
            None => 15500,
        };
        if !(10000..=64000).contains(&width) || !(6000..=36000).contains(&height) {
            return None;
        }
        let domain = take("domain");
        let (xmin, xmax) = match (take("xmin"), take("xmax")) {
            (Some(lo), Some(hi)) => (scalar(lo)?, scalar(hi)?),
            (None, None) => bounds(domain?)?,
            _ => return None,
        };
        if let Some(d) = domain {
            if bounds(d)? != (xmin, xmax) {
                return None;
            }
        }
        let ymin = scalar(take("ymin")?)?;
        let ymax = scalar(take("ymax")?)?;
        let samples = take("samples").unwrap_or("25").parse().ok()?;
        if !(2..=512).contains(&samples) {
            return None;
        }
        let grid = match take("grid") {
            None | Some("none") => None,
            Some("major") => {
                let style = take("grid style").unwrap_or("gray!40");
                Some(theme::color(
                    preamble,
                    style.strip_prefix("color=").unwrap_or(style),
                )?)
            }
            _ => return None,
        };
        let legend = Legend::parse(take("legend style").unwrap_or("anchor=north east"))?;
        let x = Ticks::new(
            xmin,
            xmax,
            take("xtick"),
            take("xticklabels"),
            take("xlabel"),
        )?;
        let y = Ticks::new(
            ymin,
            ymax,
            take("ytick"),
            take("yticklabels"),
            take("ylabel"),
        )?;
        if !keys.is_empty() {
            return None;
        }
        Some(Self {
            width,
            height,
            min: (xmin, ymin),
            max: (xmax, ymax),
            samples,
            grid,
            x,
            y,
            legend,
        })
    }

    fn accepts(&self, (x, y): Point) -> bool {
        let inside = |v: f64, lo, hi| (lo - 1e-9..=hi + 1e-9).contains(&v);
        inside(x, self.min.0, self.max.0) && inside(y, self.min.1, self.max.1)
    }

    fn line<'a>(&self, input: &'a str, preamble: &str, js: &Dimensions) -> Option<(Line, &'a str)> {
        let tail = input.strip_prefix(r"\addplot")?;
        let (style, rest) = option(tail).unwrap_or(("", tail));
        let mut color = [0; 3];
        let mut width = 40;
        let mut dash = None;
        let mut marks = false;
        let mut radius = 170;
        let mut has_mark = false;
        for field in fields(style, ',')? {
            match field {
                "" | "solid" | "thin" => {}
                "thick" => width = 80,
                "very thick" => width = 120,
                "semithick" => width = 60,
                "dashed" => dash = Some((300, 300)),
                "densely dashed" => dash = Some((300, 200)),
                "only marks" => marks = true,
                "mark=*" => has_mark = true,
                "mark=none" => {}
                _ if field.starts_with("mark size=") => {
                    radius = (js.axis(field.strip_prefix("mark size=")?)? / js.em()).round() as i32;
                    if !(10..=700).contains(&radius) {
                        return None;
                    }
                }
                _ => color = theme::color(preamble, field.strip_prefix("color=").unwrap_or(field))?,
            }
        }
        if marks != has_mark {
            return None;
        }
        let (data, rest) = if let Some(rest) = rest.trim_start().strip_prefix("coordinates") {
            let (mut raw, rest) = group(rest)?;
            let mut points = vec![];
            while !raw.trim().is_empty() {
                let (p, t) = pair(raw)?;
                if !self.accepts(p) || points.len() == 256 {
                    return None;
                }
                points.push(p);
                raw = t;
            }
            if points.len() < if marks { 1 } else { 2 } {
                return None;
            }
            (Data::Points(points), rest)
        } else {
            if marks {
                return None;
            }
            let (raw, rest) = group(rest)?;
            let f = Expr::parse(raw)?;
            // Two finite samples on either side of a pole must never
            // become an apparently continuous line through the plot.
            if !f.continuous() {
                return None;
            }
            for i in 0..self.samples {
                let x =
                    self.min.0 + (self.max.0 - self.min.0) * i as f64 / (self.samples - 1) as f64;
                if !self.accepts((x, f.value(x)?)) {
                    return None;
                }
            }
            (Data::Function(f), rest)
        };
        let rest = rest.trim_start().strip_prefix(';')?.trim_start();
        let (label, rest) = if let Some(rest) = rest.strip_prefix(r"\addlegendentry") {
            let (body, rest) = group(rest)?;
            (Some(plain_label(body)?), rest.trim_start())
        } else {
            (None, rest)
        };
        Some((
            Line {
                color,
                width,
                dash,
                dots: marks.then_some(radius),
                data,
                label,
            },
            rest,
        ))
    }
}

pub(in super::super) fn chart(js: &Dimensions, preamble: &str, text: &str) -> Option<String> {
    if !text.contains(r"\begin{axis}") || text.len() > 32768 {
        return None;
    }
    let clean = strip_comments(text);
    let axis = clean
        .trim()
        .strip_prefix(r"\begin{tikzpicture}")?
        .trim()
        .strip_suffix(r"\end{tikzpicture}")?
        .trim()
        .strip_prefix(r"\begin{axis}")?
        .trim()
        .strip_suffix(r"\end{axis}")?;
    let (opts, rest) = option(axis)?;
    let axis = Axis::parse(js, preamble, opts)?;
    let mut rest = rest.trim();
    let mut curves = vec![];
    while !rest.is_empty() {
        if curves.len() == 8 {
            return None;
        }
        let (line, tail) = axis.line(rest, preamble, js)?;
        curves.push(line);
        rest = tail;
    }
    if curves.is_empty() {
        return None;
    }
    axis.draw(&curves)
}
