//! The native LaTeX picture environment. Retain the declared frame even
//! when a label overhangs it. Coordinates are measured from the lower left.
mod overlay;
use super::super::{
    command, group, jsclasses::Dimensions, layout::points, option, strip_comments, Document, Result,
};
use super::sketch::{pt, Axes, Call, Pen, Position};
use super::{nodes, Color, Item, Label, Point, Scene, Shape};
use std::collections::BTreeMap;

const PT: f64 = 72. / 72.27;
const CM: f64 = 72. / 2.54;
const LIMIT: f64 = 2000.;

pub(crate) fn empty_top_line(body: &str) -> bool {
    let clean = strip_comments(body);
    let Some(s) = clean.trim().strip_prefix(r"\noindent") else {
        return false;
    };
    let Some(t) = s.trim_start().strip_prefix(r"\makebox") else {
        return false;
    };
    let Some((r"\textwidth", t)) = option(t) else {
        return false;
    };
    let Some(("", t)) = group(option(t).map_or(t, |x| x.1)) else {
        return false;
    };
    let Some(t) = t.trim_start().strip_prefix(r"\par") else {
        return false;
    };
    let Some(t) = t.trim_start().strip_prefix(r"\vspace*") else {
        return false;
    };
    matches!(group(t),Some((r"-\baselineskip",after))if after.trim().is_empty())
}

#[derive(Clone, Copy)]
pub(crate) struct Settings {
    unit: Option<f64>,
    pen: Option<f64>,
    absolute: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            unit: Some(PT),
            absolute: false,
            pen: Some(0.4 * PT),
        }
    }
}

impl Settings {
    pub(crate) fn set<'a>(&mut self, cmd: &str, t: &'a str) -> Option<&'a str> {
        match cmd {
            "setlength" | "addtolength" => {
                let (name, t) = group(t)?;
                if name.trim() != r"\unitlength" {
                    return None;
                }
                let (n, tail) = group(t)?;
                let absolute = n.contains("true");
                let dim = points(&n.replace("true", ""));
                self.unit = if cmd == "setlength" {
                    self.absolute = absolute;
                    dim
                } else if self.absolute == absolute {
                    self.unit.zip(dim).map(|(a, b)| a + b)
                } else {
                    None
                };
                Some(tail)
            }
            "unitlength" => {
                let s = t.trim_start();
                let s = s.strip_prefix('=').unwrap_or(s).trim_start();
                let end = s.find(|c: char| !c.is_ascii_digit() && !matches!(c, '+' | '-' | '.'))?;
                let absolute = s[end..].starts_with("true");
                let value = s.get(..end + if absolute { 6 } else { 2 })?;
                self.unit = Some(points(&value.replace("true", ""))?);
                self.absolute = absolute;
                Some(&s[value.len()..])
            }
            "thinlines" | "thicklines" => {
                self.pen = Some(if cmd == "thinlines" { 0.4 } else { 0.8 } * PT);
                Some(t)
            }
            "linethickness" => {
                let (v, tail) = group(t)?;
                self.pen = points(v);
                Some(tail)
            }
            _ => None,
        }
    }

    fn length(self, s: &str) -> Option<f64> {
        let v = s
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(|x| self.unit.map(|u| x * u))
            .or_else(|| points(s))?;
        (v.abs() <= LIMIT).then_some(v)
    }
    fn pair(self, s: &str) -> Option<(Point, &str)> {
        let (args, t) = super::pair(s)?;
        let (x, y) = args.split_once(',')?;
        Some(((self.length(x)?, self.length(y)?), t))
    }
}

enum Part<'a> {
    Segment(Point, Point, bool),
    Circle(Point, f64, bool),
    Quadratic(Point, Point, Point),
    Text(Point, &'a str),
}

struct Picture<'a> {
    size: Point,
    offset: Point,
    unit: f64,
    absolute: bool,
    items: Vec<(f64, Part<'a>)>,
}

fn valid(p: Point) -> Option<Point> {
    (p.0.abs() <= LIMIT && p.1.abs() <= LIMIT).then_some(p)
}

impl<'a> Picture<'a> {
    fn parse(mut s: &'a str, mut cfg: Settings) -> Option<Self> {
        let absolute = cfg.absolute;
        let unit = cfg.unit.filter(|v| *v > 0.00001).unwrap_or(CM);
        let (size, rest) = cfg.pair(s)?;
        if size.0 < 0.01 || size.1 < 0.01 {
            return None;
        }
        let offset;
        (offset, s) = if rest.trim_start().starts_with('(') {
            cfg.pair(rest)?
        } else {
            ((0., 0.), rest)
        };
        let mut items = vec![];
        while !s.trim_start().is_empty() {
            let (cmd, t) = command(s.trim_start())?;
            if let Some(tail) = cfg.set(cmd, t) {
                s = tail;
                continue;
            }
            let width = cfg.pen.filter(|n| (0.001..=12.).contains(n))?;
            if items.len() >= 95 {
                return None;
            }
            match cmd {
                "put" | "multiput" => {
                    let (p, t) = cfg.pair(t)?;
                    let (step, count, t) = if cmd == "multiput" {
                        let (step, t) = cfg.pair(t)?;
                        let (n, t) = group(t)?;
                        (step, n.trim().parse::<usize>().ok()?, t)
                    } else {
                        ((0., 0.), 1, t)
                    };
                    if count == 0 || count > 95 - items.len() {
                        return None;
                    }
                    let (content, tail) = group(t)?;
                    for i in 0..count {
                        let k = i as f64;
                        let at = valid((p.0 + k * step.0, p.1 + k * step.1))?;
                        let part = match command(content.trim()) {
                            Some((name @ ("line" | "vector"), args)) => {
                                // For nonvertical slopes TeX's length is
                                // the horizontal projection of the line.
                                let (slope, args) = super::pair(args)?;
                                let (x, y) = slope.split_once(',')?;
                                let (x, y) =
                                    (x.trim().parse::<f64>().ok()?, y.trim().parse::<f64>().ok()?);
                                let base = if x == 0. { y.abs() } else { x.abs() };
                                if base == 0. {
                                    return None;
                                }
                                let (length, "") = group(args)? else {
                                    return None;
                                };
                                let n = cfg.length(length)? / base;
                                let end = valid((at.0 + x * n, at.1 + y * n))?;
                                Part::Segment(at, end, name == "vector")
                            }
                            Some(("circle", args)) => {
                                let filled = args.trim_start().starts_with('*');
                                let args = args.trim_start().strip_prefix('*').unwrap_or(args);
                                let (diameter, "") = group(args)? else {
                                    return None;
                                };
                                let r = cfg.length(diameter)? * 0.5;
                                if r < 0.001 {
                                    return None;
                                }
                                Part::Circle(at, r, filled)
                            }
                            Some((
                                "oval" | "framebox" | "makebox" | "put" | "multiput" | "qbezier"
                                | "rule" | "includegraphics",
                                _,
                            )) => return None,
                            _ => Part::Text(at, content.trim()),
                        };
                        items.push((width, part));
                    }
                    s = tail;
                }
                "qbezier" => {
                    let (dots, t) = option(t).unwrap_or(("0", t));
                    if dots.trim() != "0" {
                        return None;
                    }
                    let (a, t) = cfg.pair(t)?;
                    let (control, t) = cfg.pair(t)?;
                    let (b, t) = cfg.pair(t)?;
                    items.push((width, Part::Quadratic(a, control, b)));
                    s = t;
                }
                _ => return None,
            }
        }
        (!items.is_empty()).then_some(Self {
            size,
            offset,
            unit,
            absolute,
            items,
        })
    }

    fn graph(&self, js: &Dimensions, src: &str) -> Option<nodes::Graph> {
        let scale = if self.absolute { 1. } else { js.mag() };
        let to_mp = |d: f64| (d * scale * 1000.).round() as i32;
        let (w, h) = (to_mp(self.size.0), to_mp(self.size.1));
        if w <= 0 || h <= 0 || w as f64 > 1000. * js.measure || h as f64 > 1000. * js.depth {
            return None;
        }
        let axes = Axes {
            units: [self.unit * scale * 1000.; 2],
            frame: Some([w as f64, h as f64]),
        };
        let at = |(x, y): Point| {
            let p = [
                (x - self.offset.0) * scale * 1000.,
                (self.size.1 + self.offset.1 - y) * scale * 1000.,
            ];
            p.iter().all(|x| x.abs() <= 2_000_000.).then_some(p)
        };
        let mut labels = vec![];
        let mut paths = vec![];
        for &(width, ref part) in &self.items {
            let width = to_mp(width);
            if !(1..=12000).contains(&width) {
                return None;
            }
            let pen = Pen {
                width,
                ..Pen::default()
            };
            paths.push(match *part {
                Part::Segment(a, b, arrow) => {
                    let mut c = Call::new("segment");
                    c.flag("vector", arrow);
                    axes.shape(c, &[at(a)?, at(b)?], pen)
                }
                Part::Circle(p, r, fill) => {
                    let radius = to_mp(r);
                    if !(1..=1_000_000).contains(&radius) {
                        return None;
                    }
                    let pen = if fill {
                        Pen {
                            fill: Some([0; 3]),
                            ..Pen::default()
                        }
                    } else {
                        pen
                    };
                    let mut c = Call::new("ring");
                    c.paint(pen, false);
                    c.finish(format!("{}, {}", axes.at(at(p)?), pt(radius)))
                }
                Part::Quadratic(a, c, b) => {
                    axes.shape(Call::new("quadratic"), &[at(a)?, at(c)?, at(b)?], pen)
                }
                Part::Text(p, txt) => {
                    if labels.len() >= 64 {
                        return None;
                    }
                    labels.push(nodes::label(
                        js,
                        src,
                        Position::Pin(at(p)?, "baseline", 0.),
                        "inner sep=0pt",
                        txt,
                    )?);
                    continue;
                }
            });
        }
        (!labels.is_empty()).then_some(nodes::Graph {
            axes,
            labels,
            paths,
        })
    }

    // Other classes and pictures without labels use the standard drawing
    // primitive. Validate every item before emitting any part of the picture.
    fn drawing(&self, src: &str, fg: Color) -> Option<String> {
        let (w, h) = (self.size.0 / CM, self.size.1 / CM);
        let cm = |(x, y): Point| ((x - self.offset.0) / CM, (y - self.offset.1) / CM);
        let mut items = vec![];
        for &(width, ref item) in &self.items {
            let mut fill = false;
            let shape = match *item {
                Part::Segment(a, b, arrow) => Shape::Line(cm(a), cm(b), arrow, false),
                Part::Circle(p, r, solid) => {
                    fill = solid;
                    Shape::Circle(cm(p), r / CM)
                }
                Part::Text(p, txt) => {
                    let label = Label::parse(txt, "", src, Some(10. * PT / CM), None)?;
                    let (x, y) = cm(p);
                    Shape::Caption((x + label.width / 2., y), label)
                }
                Part::Quadratic(a, c, b) => Shape::Path(
                    (0..=64)
                        .map(|i| {
                            let t = f64::from(i) / 64.;
                            let f = |a, c, b| {
                                (1. - t) * (1. - t) * a + 2. * (1. - t) * t * c + t * t * b
                            };
                            cm((f(a.0, c.0, b.0), f(a.1, c.1, b.1)))
                        })
                        .collect(),
                    false,
                ),
            };
            items.push(Item {
                shape,
                stroke: (!fill).then_some(fg),
                fill: fill.then_some(fg),
                pen: (width * 100.).round().max(1.) as usize,
                dash: false,
            });
        }
        let scene = Scene {
            source: src,
            fg,
            nodes: BTreeMap::new(),
            items,
            x0: 0.,
            y0: 0.,
            x1: w,
            y1: h,
            scale: 1.,
            node_font: None,
            column: None,
            inset: 210.,
            unit: (1., 1.),
            origin: (0., 0.),
        };
        scene.emit(
            (self.size.0 * 100. + 420.).min(42000.),
            (self.size.1 * 100. + 420.).min(45000.),
        )
    }
}

impl Document {
    pub(crate) fn latex_picture(&mut self, body: &str, depth: usize) -> Result<bool> {
        if body.len() > 32768 {
            return Ok(false);
        }
        let clean = strip_comments(body);
        let Some(pic) = Picture::parse(&clean, self.picture) else {
            return overlay::render(self, &clean, depth);
        };
        let src = &self.text[..self.preamble_end];
        if let Some(graph) = self.layout.dimensions().and_then(|js| pic.graph(js, src)) {
            graph.write(self, depth, 1.)?;
            self.notes.insert(
                "picture の座標と数式ラベルを編集できる図に変換。曲線と矢印の先端は近似".into(),
            );
        } else if let Some(draw) =
            pic.drawing(src, self.layout.theme.as_ref().map_or([0; 3], |t| t.fg))
        {
            self.paragraph();
            self.emit(draw);
            self.paragraph();
            self.notes
                .insert("picture を作図命令に変換。ラベルの位置と曲線は近似".into());
        } else {
            return Ok(false);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_units_and_slope_are_physical() {
        let src = r"(80,60)(-5,-4)\put(20,4){\line(-2,1){10}}
        \put(1,4){\vector(0,-1){4}}\multiput(5,0)(3,2){3}{\circle*{2}}
        \linethickness{1bp}\qbezier(0,0)(45,20)(60,5)";
        let mut cfg = Settings::default();
        assert_eq!(cfg.set("setlength", r"{\unitlength}{2bp}D"), Some("D"));
        let pic = Picture::parse(src, cfg).unwrap();
        assert_eq!(pic.size, (160., 120.));
        assert_eq!(pic.offset, (-10., -8.));
        assert_eq!(pic.items.len(), 6);
        assert!(matches!(
            pic.items[0].1,
            Part::Segment((40., 8.), (20., 18.), false)
        ));
        assert!(matches!(
            pic.items[1].1,
            Part::Segment((2., 8.), (2., 0.), true)
        ));
        assert!(matches!(pic.items[4].1, Part::Circle((22., 8.), 2., true)));
        assert_eq!(pic.items[5].0, 1.);
        assert!(pic.drawing("", [0; 3]).unwrap().contains("polyline("));
    }

    #[test]
    fn keep_unknown_or_out_of_bounds_pictures_for_review() -> Result<()> {
        for src in [
            r"(100,50)\put(2,3){\vector(0,0){5}}",
            r"(100,50)\put(3,4){\circle{-1}}",
            r"(100,50)\put(inf,3){x}",
            r"(100,50)\multiput(1,2)(3,4){5000000}{x}",
            r"(100,50)\qbezier[80](0,0)(1,2)(2,0)",
            r"(100,50)\put(1,2){x}\unknown{y}",
            r"(100,50)\put(1,2){x}\put(1,2){\line(2,1){4}other}",
        ] {
            assert!(Picture::parse(src, Settings::default()).is_none(), "{src}");
        }
        let s = r"\documentclass{jsarticle}
\begin{document}
\begin{picture}(10,10)\put(1,2){x}\unknown{y}\end{picture}
\end{document}";
        let doc = Document::parse(s, false)?;
        assert_eq!(
            doc.pending,
            [r"\begin{picture}(10,10)\put(1,2){x}\unknown{y}\end{picture}"]
        );
        Ok(())
    }
}
