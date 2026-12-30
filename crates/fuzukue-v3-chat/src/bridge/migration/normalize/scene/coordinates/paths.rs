//! Literal paths, plot samples and labels at given parameters on a curve.
//! Unknown path operations fail the entire sketch, including trailing input.
use super::super::sketch::Pen;
use super::*;

#[derive(Default)]
struct Brush {
    pen: Pen,
    text: Option<[u8; 3]>,
    arrow: i32,
    reverse: bool,
    shorten: [i32; 2],
    tips: Option<&'static str>,
    pattern: &'static str,
    brace: Option<(i32, i32)>,
}
impl Brush {
    fn segment(&self, p: Point, q: Point) -> Option<[Point; 2]> {
        if self.shorten == [0; 2] {
            return Some([p, q]);
        }
        let [start, end] = self.shorten.map(f64::from);
        let len = (q[0] - p[0]).hypot(q[1] - p[1]);
        if len <= start + end || len == 0. {
            return None;
        }
        Some([
            valid(interpolate(p, q, start / len))?,
            valid(interpolate(q, p, end / len))?,
        ])
    }

    fn line(&self, name: &'static str, last: bool) -> Call {
        let mut c = Call::new(name);
        if let Some(tips) = self.tips {
            c.string("tips", tips);
        }
        if last && self.arrow > 0 {
            c.option("arrow", pt(self.arrow));
        }
        if !self.pattern.is_empty() {
            c.string("pattern", self.pattern);
        }
        c
    }
}
fn interpolate([x, y]: Point, [u, v]: Point, t: f64) -> Point {
    [x + t * (u - x), y + t * (v - y)]
}
fn param(a: Point, b: Point, curve: Option<(Point, Point)>, t: f64) -> (Point, f64) {
    // De Casteljau's last segment gives both the point and its tangent.
    let (a, b) = if let Some((u, v)) = curve {
        let m = interpolate(u, v, t);
        (
            interpolate(interpolate(a, u, t), m, t),
            interpolate(m, interpolate(v, b, t), t),
        )
    } else {
        (a, b)
    };
    (interpolate(a, b, t), (b[1] - a[1]).atan2(b[0] - a[0]))
}
fn annotation(s: &str) -> Option<(&str, &str, &str)> {
    let t = s.trim_start().strip_prefix("node")?;
    let (opts, t) = option(t).unwrap_or(("", t));
    let (body, t) = group(t)?;
    Some((opts, body, t.trim_start()))
}
impl Plot<'_> {
    fn brush(&self, cmd: &str, opts: &str) -> Option<Brush> {
        let mut b = Brush::default();
        let mut decorate = false;
        for part in fields(opts, ',')? {
            match part {
                "" | "line cap=round" | "line join=round" | "draw" | "rounded corners" => (),
                s if nodes::stroke_width(s).is_some() => (),
                "dashed" => b.pattern = "dashed",
                "densely dashed" => b.pattern = "dense",
                "loosely dashed" => b.pattern = "loose",
                "densely dotted" => b.pattern = "dotted",
                "decorate" => decorate = true,
                _ if part.starts_with("shorten ") => {
                    let (key, value) = part.split_once('=')?;
                    let index = match key.trim() {
                        "shorten <" => 0,
                        "shorten >" => 1,
                        _ => return None,
                    };
                    b.shorten[index] = self.js.space(value.trim())?;
                }
                "<->" => b.tips = Some("both"),
                "|<->|" => b.tips = Some("measure"),
                "<-" | "{Latex}-" | "{Stealth}-" => {
                    b.arrow = self.length("4.8pt")?;
                    b.reverse = true;
                }
                "->" | "-{Latex}" | "-{Stealth}" => b.arrow = self.length("4.8pt")?,
                _ if part.starts_with("-{Latex[") => {
                    let body = part.strip_prefix("-{Latex[length=")?.strip_suffix("]}")?;
                    b.arrow = self.length(body)?;
                }
                _ if part.starts_with("decoration=") => {
                    let value = unwrap(part.strip_prefix("decoration=")?);
                    let mut h = self.length("2.5pt")?;
                    let mut raise = 0;
                    let mut params = fields(value, ',')?.into_iter();
                    if params.next()? != "brace" {
                        return None;
                    }
                    for arg in params {
                        let (key, val) = arg.split_once('=')?;
                        match key.trim() {
                            "raise" => raise = self.js.space(val)?,
                            "amplitude" => h = self.length(val)?,
                            _ => return None,
                        }
                    }
                    if h == 0 {
                        return None;
                    }
                    b.brace = Some((h, raise));
                }
                _ if ["draw=", "fill=", "rounded corners="]
                    .iter()
                    .any(|k| part.starts_with(k)) =>
                {
                    ()
                }
                // A named path colour is inherited by attached nodes.
                // Explicit draw= and fill= only affect the path itself.
                _ => {
                    b.text = Some(theme::color(
                        self.src,
                        part.strip_prefix("color=").unwrap_or(part),
                    )?)
                }
            }
        }
        if decorate != b.brace.is_some() || decorate && (b.arrow > 0 || !b.pattern.is_empty()) {
            return None;
        }
        b.pen = nodes::style(self.js, self.src, opts, matches!(cmd, "draw" | "filldraw"))?;
        if b.shorten != [0; 2]
            && (decorate || b.pen.width == 0 || b.pen.fill.is_some() || cmd != "draw")
        {
            return None;
        }
        if b.tips.is_some()
            && (b.arrow != 0
                || decorate
                || !b.pattern.is_empty()
                || b.pen.width == 0
                || b.pen.fill.is_some()
                || cmd != "draw")
        {
            return None;
        }
        if matches!(cmd, "fill" | "filldraw") && b.pen.fill.is_none() {
            b.pen.fill = Some(b.pen.stroke);
        }
        if b.pen.width == 0 {
            b.pen.stroke = [0; 3];
        }
        Some(b)
    }
    fn samples<'s>(&self, s: &'s str) -> Option<(Vec<Point>, bool, &'s str)> {
        let t = s.trim_start().strip_prefix("plot")?;
        let (how, t) = option(t).unwrap_or(("", t));
        if !matches!(how, "" | "smooth") {
            return None;
        }
        let (mut points, t) = group(t.trim_start().strip_prefix("coordinates")?)?;
        let mut out = vec![];
        while !points.trim().is_empty() {
            if out.len() >= 512 {
                return None;
            }
            let (p, tail) = pair(points)?;
            out.push(self.point(p)?);
            points = tail;
        }
        (out.len() >= 2).then_some((out, how == "smooth", t.trim_start()))
    }
    fn plot(&mut self, b: &Brush, s: &str) -> Option<()> {
        let axes = self.graph.axes;
        if b.brace.is_some() || b.arrow > 0 || !b.pattern.is_empty() || b.pen.corner != 0 {
            return None;
        }
        let (a, smooth, t) = self.samples(s)?;
        if t.is_empty() {
            let mut c = Call::new("plot");
            c.flag("smooth", smooth);
            c.paint(b.pen, false);
            return self.push(c.finish(axes.points(&a)));
        }
        let (d, second, t) = self.samples(t.strip_prefix("--")?)?;
        if second != smooth
            || a.len() + d.len() > 512
            || t.strip_prefix("--")?.trim() != "cycle"
            || b.pen.width != 0
        {
            return None;
        }
        let mut c = Call::new("ribbon");
        let [r, g, blue] = b.pen.fill?;
        c.option("fill", format!("({r}, {g}, {blue})"));
        if !smooth {
            c.option("smooth", false);
        }
        self.push(c.finish(format!("{}, {}", axes.points(&a), axes.points(&d))))
    }
    fn filled(&mut self, b: &Brush, first: Point, mut rest: &str) -> Option<()> {
        let mut pts = vec![first];
        while !rest.trim().is_empty() {
            let t = rest.trim_start().strip_prefix("--")?.trim_start();
            if t == "cycle" {
                break;
            }
            if pts.len() >= 512 {
                return None;
            }
            let (p, t) = pair(t)?;
            pts.push(self.point(p)?);
            rest = t;
        }
        if pts.len() < 3
            || b.arrow != 0
            || !b.pattern.is_empty()
            || b.pen.corner != 0
            || b.brace.is_some()
        {
            return None;
        }
        let mut c = Call::new("plot");
        c.flag("closed", true);
        c.paint(b.pen, false);
        self.push(c.finish(self.graph.axes.points(&pts)))
    }
    fn shape(&mut self, name: &str, center: Point, t: &str, b: &Brush) -> Option<()> {
        if b.brace.is_some() || b.arrow > 0 || !b.pattern.is_empty() {
            return None;
        }
        let axes = self.graph.axes;
        let (args, tail) = pair(t)?;
        let mut call = match name {
            "rectangle" => Call::new("panel"),
            "circle" => Call::new("ring"),
            "ellipse" => Call::new("oval"),
            _ => return None,
        };
        if name != "rectangle" && b.pen.corner != 0 {
            return None;
        }
        call.paint(b.pen, false);
        let end = match name {
            "rectangle" => axes.at(self.point(args)?),
            "circle" => {
                let radii = [self.coord(args, 0)?, self.coord(args, 1)?];
                if radii
                    .iter()
                    .any(|n| !(1.0..=1_000_000.).contains(&n.round()))
                {
                    return None;
                }
                if radii[0].round() == radii[1].round() {
                    pt(radii[0].round() as i32)
                } else {
                    call = Call::new("oval");
                    call.paint(b.pen, false);
                    axes.pair(radii)
                }
            }
            _ => {
                let (x, y) = args.split_once(" and ")?;
                let radii = valid([self.coord(x, 0)?, self.coord(y, 1)?])?;
                if radii.iter().any(|v| *v < 0.5) {
                    return None;
                }
                axes.pair(radii)
            }
        };
        self.push(call.finish(format!("{}, {}", axes.at(center), end)))?;
        if !tail.trim().is_empty() {
            let (opts, body, "") = annotation(tail)? else {
                return None;
            };
            self.label(
                center,
                &nodes::expand(opts, &self.styles)?,
                body,
                0.,
                b.text,
            )?;
        }
        Some(())
    }

    pub(super) fn route(&mut self, cmd: &str, opts: &str, s: &str) -> Option<()> {
        use Endpoint::{Anchor, Point as At};
        let b = self.brush(cmd, opts)?;
        let axes = self.graph.axes;
        // Shortening and paired arrows apply to the whole path. Only
        // handle a single straight segment between two known points.
        let segment_only = b.reverse || b.tips.is_some() || b.shorten != [0; 2];
        if s.trim_start().starts_with("plot") {
            if segment_only {
                return None;
            }
            return self.plot(&b, s);
        }
        let (loc, mut rest) = pair(s)?;
        let mut a = self.endpoint(loc)?;
        let first = a;
        rest = rest.trim_start();
        if segment_only && !(rest.starts_with("--") || rest.starts_with("to")) {
            return None;
        }
        if let At(p) = a {
            for op in ["circle", "ellipse", "rectangle"] {
                if let Some(t) = rest.strip_prefix(op) {
                    return self.shape(op, p, t, &b);
                }
            }
            if b.pen.fill.is_some() {
                return self.filled(&b, p, rest);
            }
        }
        if b.pen.corner != 0 || b.pen.fill.is_some() {
            return None;
        }
        let mut count = 0;
        while !rest.is_empty() {
            count += 1;
            if count > 96 {
                return None;
            }
            if rest.strip_prefix("--").is_some_and(|s| s.trim() == "cycle") {
                // A closing segment returns to the first point of this subpath.
                // Keep the dash style on the return edge as well.
                let (At(p), At(q)) = (a, first) else {
                    return None;
                };
                if count < 3 || p == q || segment_only || b.arrow > 0 || b.brace.is_some() {
                    return None;
                }
                return self.push(axes.shape(b.line("segment", true), &[p, q], b.pen));
            }
            let mut curve = None;
            let mut elbow = None;
            let t = if let Some(t) = rest.strip_prefix("..") {
                let (u, t) = pair(t.trim_start().strip_prefix("controls")?)?;
                let (v, t) = pair(t.trim_start().strip_prefix("and")?)?;
                curve = Some((self.point(u)?, self.point(v)?));
                t.trim_start().strip_prefix("..")?
            } else if let Some(t) = rest.strip_prefix("|-") {
                elbow = Some(0);
                t
            } else if let Some(t) = rest.strip_prefix("-|") {
                elbow = Some(1);
                t
            } else {
                rest.strip_prefix("--")
                    .or_else(|| rest.strip_prefix("to"))?
            };
            let (mut note, t) = if let Some((spec, body, tail)) = annotation(t) {
                (Some((spec, body, 0.5)), tail)
            } else {
                (None, t)
            };
            let (loc, t) = pair(t)?;
            let z = self.endpoint(loc)?;
            rest = t.trim_start();
            if let Some((spec, body, tail)) = annotation(rest) {
                if note.is_some() {
                    return None;
                }
                note = Some((spec, body, 1.));
                rest = tail;
            }
            let last = rest.is_empty();
            if segment_only && (count != 1 || !last || !matches!((&a, &z), (At(_), At(_)))) {
                return None;
            }
            if elbow.is_some() && (curve.is_some() || note.is_some() || b.brace.is_some()) {
                return None;
            }
            let ink = b.pen.width > 0;
            match (a, z) {
                (At(mut p), At(q)) => {
                    if p == q {
                        return None;
                    }
                    if let Some(dir) = elbow {
                        let mut mid = q;
                        mid[dir] = p[dir];
                        if ink && mid != p {
                            self.push(axes.shape(b.line("segment", false), &[p, mid], b.pen))?;
                        }
                        p = mid;
                    }
                    if ink {
                        let cmd = if let Some((u, v)) = curve {
                            if b.brace.is_some() || !b.pattern.is_empty() {
                                return None;
                            }
                            axes.shape(b.line("cubic", last), &[p, u, v, q], b.pen)
                        } else if let Some((h, r)) = b.brace {
                            let mut c = Call::new("brace_line");
                            if pt(h) != "2.5" {
                                c.option("height", pt(h));
                            }
                            if r != 0 {
                                c.option("raise", pt(r));
                            }
                            axes.shape(c, &[p, q], b.pen)
                        } else {
                            // pos and midway below refer to the original path.
                            let mut points = b.segment(p, q)?;
                            if b.reverse {
                                points.reverse();
                            }
                            axes.shape(b.line("segment", last), &points, b.pen)
                        };
                        self.push(cmd)?;
                    }
                    if let Some((opts, body, default)) = note {
                        let opts = nodes::expand(opts, &self.styles)?;
                        let t = if let Some(v) = get(&opts, "pos") {
                            num(v)?
                        } else if has(&opts, "midway") {
                            0.5
                        } else {
                            default
                        };
                        if !(0.0..=1.).contains(&t) {
                            return None;
                        }
                        let (point, angle) = param(p, q, curve, t);
                        self.label(point, &opts, body, angle, b.text)?;
                    }
                }
                (At(p), Anchor(i, side)) | (Anchor(i, side), At(p)) => {
                    if curve.is_some()
                        || elbow.is_some()
                        || b.brace.is_some()
                        || note.is_some()
                        || !ink
                    {
                        return None;
                    }
                    let mut c = b.line("join_pin", last);
                    c.string("side", side);
                    c.flag("reverse", matches!(a, At(_)));
                    c.paint(b.pen, false);
                    self.push(c.finish(format!("{}, {}", i + 1, axes.at(p))))?;
                }
                (Anchor(i, start), Anchor(j, end)) => {
                    if !matches!(
                        (start, end),
                        ("right", "left")
                            | ("below", "above")
                            | ("above", "below")
                            | ("left", "right")
                    ) || curve.is_some()
                        || elbow.is_some()
                        || b.brace.is_some()
                        || !ink
                        || i == j
                    {
                        return None;
                    }
                    let mut c = Call::new("connector");
                    if last && b.arrow > 0 {
                        c.string("arrow", "end");
                    }
                    c.flag("dashed", !b.pattern.is_empty());
                    c.paint(b.pen, false);
                    if let Some((opts, body, _)) = note {
                        let opts =
                            nodes::expand(&format!("{},{}", self.defaults, opts), &self.styles)?;
                        let side = if has(&opts, "above") {
                            "above"
                        } else if has(&opts, "below") {
                            "below"
                        } else {
                            "center"
                        };
                        if self.graph.labels.len() >= 64 {
                            return None;
                        }
                        let pos = Position::Along(self.graph.paths.len(), side);
                        self.graph
                            .labels
                            .push(nodes::label(self.js, self.src, pos, &opts, body)?);
                    }
                    self.push(c.finish(format!("{}, {}", i + 1, j + 1)))?;
                }
            }
            a = z;
        }
        (count > 0).then_some(())
    }
}
