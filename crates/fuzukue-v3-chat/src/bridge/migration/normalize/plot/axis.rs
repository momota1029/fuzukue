//! Single linear pgfplots axes. Keep the function in the manuscript as
//! a function, so its author can change a coefficient without editing paths.
mod render;
use super::super::{fields, jsclasses::Dimensions, scene::plain_label, strip_comments, theme};
use super::{expression::Expr, group, option, pair, scalar, Point};
use theme::Color;

struct Axis {
    // Size of the plotting rectangle, excluding labels, in 1/1000 em.
    width: i32,
    height: i32,
    pt: f64,
    em: f64,
    min: Point,
    max: Point,
    // A sampling domain can be narrower than the displayed frame.
    domain: (f64, f64),
    auto_x: bool,
    margin: Point,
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
    Function {
        expr: Expr,
        domain: (f64, f64),
        intervals: usize,
    },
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
    let range = (scalar(a)?, scalar(b)?);
    (range.0 < range.1).then_some(range)
}

fn sample_count(s: &str) -> Option<usize> {
    s.parse().ok().filter(|n| (2..=512).contains(n))
}

// pgfplots.code.tex, @enlargelimits/auto and enlarge@limit@ifconfigured.
// A fixed limit has no automatic padding. An inferred limit is extended
// by ten percent of the span at each end, without adding samples.
fn margin(value: &str, automatic: bool) -> Option<f64> {
    match value {
        "auto" => Some(if automatic { 0.1 } else { 0. }),
        "false" => Some(0.),
        "true" => Some(0.1),
        _ => {
            scalar(value.strip_prefix("rel=").unwrap_or(value)).filter(|v| (0.0..=1.0).contains(v))
        }
    }
}

fn padded(low: f64, high: f64, relative: f64) -> (f64, f64) {
    if relative == 0. {
        return (low, high);
    }
    let dx = (high - low) * relative;
    let round = |v: f64| (v * 1e12).round() / 1e12;
    (round(low - dx), round(high + dx))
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
        length_pt: f64,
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
            // Linear pgfplots axes use the physical span (35pt per
            // interval, at least three intervals), then snap to 1/2/5.
            let goal = (max - min) / (length_pt / 35.).floor().max(3.);
            let unit = 10.0_f64.powf(goal.log10().floor());
            let step = unit
                * match goal / unit {
                    v if v < 1.5 => 1.,
                    v if v < 3.5 => 2.,
                    v if v < 7.5 => 5.,
                    _ => 10.,
                };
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
            let (name, value) = field.split_once('=').unwrap_or((field, "true"));
            let value = unwrap_group(value.trim())?;
            match name.trim() {
                "enlargelimits" => {
                    keys.insert("enlarge x limits", value);
                    keys.insert("enlarge y limits", value);
                }
                name => {
                    keys.insert(name, value);
                }
            }
        }
        let mut take = |key| keys.remove(key);
        // pgfplots.scaling.code.tex derives a missing dimension from
        // 240:207 and reserves 45 TeX points on *each* axis. Native
        // article drawings measure em in PDF points at the design size.
        let em = js.em() * 72.27 / 72.;
        let tex_pt = js.axis("1pt")?;
        let pt = tex_pt / em;
        let w = |s| Some(f64::from(js.column_width(s)?) / tex_pt);
        let h = |s| Some(js.axis(s)? / tex_pt);
        let (w, h) = match (take("width"), take("height")) {
            (None, None) => (240., 207.),
            (Some(x), None) => (w(x)?, w(x)? * 207. / 240.),
            (None, Some(y)) => (h(y)? * 240. / 207., h(y)?),
            (Some(x), Some(y)) => (w(x)?, h(y)?),
        };
        let reserve = match take("scale only axis") {
            Some("true") => 0.,
            None | Some("false") => 45.,
            _ => return None,
        };
        let (w, h) = (w - reserve, h - reserve);
        let width = (w * pt).round() as i32;
        let height = (h * pt).round() as i32;
        if !(5000..=64000).contains(&width) || !(3000..=36000).contains(&height) {
            return None;
        }
        let domain = match take("domain") {
            Some(d) => Some(bounds(d)?),
            None => None,
        };
        let ((xmin, xmax), auto_x) = match (take("xmin"), take("xmax")) {
            (Some(lo), Some(hi)) => ((scalar(lo)?, scalar(hi)?), false),
            (None, None) => (domain?, true),
            _ => return None,
        };
        let domain = domain.unwrap_or((xmin, xmax));
        if domain.0 < xmin || domain.1 > xmax || domain.0 >= domain.1 {
            return None;
        }
        let margin = (
            margin(take("enlarge x limits").unwrap_or("auto"), auto_x)?,
            margin(take("enlarge y limits").unwrap_or("auto"), false)?,
        );
        let ymin = scalar(take("ymin")?)?;
        let ymax = scalar(take("ymax")?)?;
        let samples = sample_count(take("samples").unwrap_or("25"))?;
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
            w,
            take("xtick"),
            take("xticklabels"),
            take("xlabel"),
        )?;
        let y = Ticks::new(
            ymin,
            ymax,
            h,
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
            pt,
            em,
            min: (xmin, ymin),
            max: (xmax, ymax),
            domain,
            auto_x,
            margin,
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
        let mut width = 0.4;
        let mut dash = None;
        let mut marks = false;
        let mut domain = self.domain;
        let mut samples = self.samples;
        let mut radius = (self.pt * 2.).round() as i32;
        let mut has_mark = false;
        for field in fields(style, ',')? {
            if let Some((name, value)) = field.split_once('=') {
                match name.trim() {
                    "domain" => {
                        domain = bounds(unwrap_group(value.trim())?)?;
                        if domain.0 < self.min.0
                            || domain.1 > self.max.0
                            || (self.auto_x && domain != self.domain)
                        {
                            return None;
                        }
                        continue;
                    }
                    "samples" => {
                        samples = sample_count(unwrap_group(value.trim())?)?;
                        continue;
                    }
                    _ => {}
                }
            }
            match field {
                "" => {}
                "solid" => dash = None,
                "thin" => width = 0.4,
                "very thin" => width = 0.2,
                "thick" => width = 0.8,
                "very thick" => width = 1.2,
                "ultra thick" => width = 1.6,
                "semithick" => width = 0.6,
                "dashed" => dash = Some(3.),
                "densely dashed" => dash = Some(2.),
                "loosely dashed" => dash = Some(6.),
                "only marks" => marks = true,
                "mark=*" => has_mark = true,
                "mark=none" => {}
                _ if field.starts_with("mark size=") => {
                    let length = js.axis(field.strip_prefix("mark size=")?)?;
                    radius = (length / js.axis("1pt")? * self.pt).round() as i32;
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
            let (raw, rest) = group(rest)?;
            let points = super::Coordinates::tex(raw)?.points;
            if (!marks && points.len() < 2) || !points.iter().all(|&p| self.accepts(p)) {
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
            let intervals = samples - 1;
            for i in 0..samples {
                let (lo, hi) = domain;
                let x = if i == intervals {
                    hi
                } else {
                    lo + (hi - lo) * i as f64 / intervals as f64
                };
                if !self.accepts((x, f.value(x)?)) {
                    return None;
                }
            }
            (
                Data::Function {
                    expr: f,
                    domain,
                    intervals,
                },
                rest,
            )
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
                width: (self.pt * width).round() as i32,
                dash: dash.map(|gap| {
                    (
                        (self.pt * 3.).round() as i32,
                        (self.pt * gap).round() as i32,
                    )
                }),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguish_sample_domain_from_displayed_limits() {
        let js = Dimensions::article(360., 500., 11.);
        let plot = |opts: &str, style: &str| {
            let opts = format!("domain=-2:2,ymin=0,ymax=2,samples=101{opts}");
            let axis = Axis::parse(&js, "", &opts)?;
            let body = format!("\\addplot[blue{style}] {{1}};");
            let (series, _) = axis.line(&body, "", &js)?;
            axis.draw(&[series])
        };
        let auto = plot("", "").unwrap();
        assert!(auto.contains("numeric_axis(-2.4, 2.4,"));
        assert!(auto.contains("graph_on(frame, -2, 2, 100,"));
        for opts in [
            ",xmin=-2,xmax=2",
            ",enlargelimits=false",
            ",enlarge x limits=false",
        ] {
            let fixed = plot(opts, "").unwrap();
            assert!(fixed.contains("numeric_axis(-2, 2,"));
            assert!(fixed.contains("graph(frame, 100,"));
        }
        let fixed = ",xmin=-3,xmax=3";
        let sub = plot(fixed, ",domain={-1:0.5},samples=33").unwrap();
        assert!(sub.contains("numeric_axis(-3, 3,"));
        assert!(sub.contains("graph_on(frame, -1, 0.5, 32,"));
        let rel = plot(",enlargelimits=false,enlarge x limits={rel=0.2}", "").unwrap();
        assert!(rel.contains("numeric_axis(-2.8, 2.8,"));
        for style in [",samples=0", ",samples=513", ",domain=2:0", ",domain=-4:0"] {
            assert!(plot(fixed, style).is_none());
        }
        assert!(plot(",enlarge x limits={abs=2cm}", "").is_none());
    }

    #[test]
    fn label_reserve_precedes_rounding_and_automatic_tick_selection() {
        let js = Dimensions::article(612. - 60. * 72. / 25.4, 550., 11.);
        let a = Axis::parse(
            &js,
            "",
            r"width=.83\textwidth,height=5.1cm,domain=-3:3,ymin=.8,ymax=5.4",
        )
        .unwrap();
        let bp = |n| f64::from(n) * 0.011;
        assert!((bp(a.width) - 321.97).abs() < 0.02);
        assert!((bp(a.height) - 99.73).abs() < 0.02);
        assert_eq!(a.y.values, [2., 4.]);
        let (line, tail) = a
            .line(r"\addplot[very thick,densely dashed] {1};", "", &js)
            .unwrap();
        assert!(tail.is_empty());
        assert_eq!(line.width, 109);
        assert_eq!(line.dash, Some((272, 181)));
        let defaults = Axis::parse(&js, "", "domain=0:1,ymin=0,ymax=1").unwrap();
        let equivalent = Axis::parse(
            &js,
            "",
            "width=195pt,height=162pt,scale only axis,domain=0:1,ymin=0,ymax=1",
        )
        .unwrap();
        assert_eq!(
            (defaults.width, defaults.height),
            (equivalent.width, equivalent.height)
        );
        assert!(Axis::parse(&js, "", "width=38pt,domain=0:1,ymin=0,ymax=1").is_none());
    }

    #[test]
    fn layout_stays_in_the_library_when_endpoint_labels_are_fullwidth() {
        let js = Dimensions::article(360., 500., 10.);
        let a = Axis::parse(
            &js,
            "",
            r"domain=-1:1,ymin=0,ymax=1,xtick={-1,1},xticklabels={$-\pi$,$\pi$}",
        )
        .unwrap();
        let (point, _) = a
            .line(
                r"\addplot[only marks,mark=*,blue] coordinates {(1,1)};\addlegendentry{Point}",
                "",
                &js,
            )
            .unwrap();
        let code = a.draw(&[point]).unwrap();
        assert!(code.contains("plot_axis(-1, 1, [(-1.0, \"-π\"), (1.0, \"π\")])"));
        assert!(code.contains("dot_key(ink(0, 0, 255), 199, \"Point\")"));
        assert!(!code.contains("text_at"));
    }
}
