//! Coordinate drawings with live text, including labels along sloping lines.
//! Reject an unknown command before emitting anything from the picture.
use super::super::{command, group, jsclasses::Japanese, option, strip_comments};
use super::{has, loops::fields, nodes, num, pair, theme, value, BTreeMap};
use std::fmt::Write;

type Point = [f64; 2];

fn pt([x, y]: Point) -> Option<String> {
    (x.abs() <= 2_000_000. && y.abs() <= 2_000_000.)
        .then(|| format!("{} {}", x.round() as i32, y.round() as i32))
}
fn direction(s: &str) -> Option<[i32; 2]> {
    Some(match s {
        "left" | "east" => [-1, 0],
        "right" | "west" => [1, 0],
        "above" | "south" => [0, -1],
        "below" | "north" => [0, 1],
        "above left" | "south east" => [-1, -1],
        "above right" | "south west" => [1, -1],
        "below left" | "north east" => [-1, 1],
        "below right" | "north west" => [1, 1],
        "center" => [0, 0],
        _ => return None,
    })
}
fn unwrap(s: &str) -> &str {
    group(s)
        .filter(|(_, t)| t.trim().is_empty())
        .map_or(s, |x| x.0)
}

struct Plot<'a> {
    js: &'a Japanese,
    src: &'a str,
    units: Point,
    styles: BTreeMap<&'a str, &'a str>,
    points: BTreeMap<String, Point>,
    graph: nodes::Graph,
}

impl<'a> Plot<'a> {
    fn length(&self, s: &str) -> Option<i32> {
        self.js.space(s).filter(|n| (0..=144_000).contains(n))
    }
    fn point(&self, name: &str) -> Option<Point> {
        if let Some(p) = self.points.get(name.trim()) {
            return Some(*p);
        }
        let (x, y) = name.split_once(',')?;
        let coord = |v: &str, i: usize| {
            num(v)
                .map(|f| f * self.units[i])
                .or_else(|| self.js.space(v).map(f64::from))
        };
        let result = [coord(x, 0)?, -coord(y, 1)?];
        pt(result)?;
        Some(result)
    }
    fn options(&self, raw: &str) -> Option<String> {
        let mut opts = vec![];
        let mut size = 0;
        for s in fields(raw, ',')? {
            let v = self.styles.get(s).copied().unwrap_or(s);
            size += v.len();
            if size > 4096 {
                return None;
            }
            opts.push(v);
        }
        Some(opts.join(","))
    }
    fn shift(&self, mut p: Point, opts: &str) -> Option<Point> {
        if let Some(v) = value(opts, "xshift") {
            p[0] += f64::from(self.js.space(v)?);
        }
        if let Some(v) = value(opts, "yshift") {
            p[1] -= f64::from(self.js.space(v)?);
        }
        Some(p)
    }

    fn label(&mut self, p: Point, opts: &str, body: &str, angle: f64) -> Option<()> {
        let mut dir = [0, 0];
        for part in fields(opts, ',')? {
            match part {
                "" | "draw" | "midway" | "sloped" | "rounded corners" | "align=center" => (),
                s if direction(s).is_some() => dir = direction(s)?,
                _ => {
                    let (key, v) = part.split_once('=')?;
                    match key.trim() {
                        "anchor" => dir = direction(v.trim())?,
                        "fill" | "draw" | "color" | "font" | "xshift" | "yshift" | "pos" => (),
                        "inner sep" | "rounded corners" | "minimum width" | "minimum height"
                        | "line width" => {
                            self.length(v)?;
                        }
                        _ => return None,
                    }
                }
            }
        }
        if body.trim().is_empty() || self.graph.labels.len() >= 64 {
            return None;
        }
        let pos = pt(self.shift(p, opts)?)?;
        let angle = if has(opts, "sloped") {
            let deg = angle.to_degrees();
            let upright = if deg > 90. {
                deg - 180.
            } else if deg < -90. {
                deg + 180.
            } else {
                deg
            };
            (upright * 1000.).round() as i32
        } else {
            0
        };
        let at = format!("pin {pos} {} {} {angle}", dir[0], dir[1]);
        self.graph
            .labels
            .push(nodes::label(self.js, self.src, at, opts, body.trim())?);
        Some(())
    }
    fn push(&mut self, path: String) -> Option<()> {
        if self.graph.paths.len() >= 96 {
            return None;
        }
        self.graph.paths.push(path);
        Some(())
    }
    fn node(&mut self, opts: &str, rest: &str) -> Option<()> {
        let rest = rest.trim_start();
        let (name, rest) = if rest.starts_with('(') {
            pair(rest)?
        } else {
            ("", rest)
        };
        let (loc, t) = pair(rest.trim_start().strip_prefix("at")?)?;
        let p = self.point(loc)?;
        let (body, tail) = group(t)?;
        if !tail.trim().is_empty() {
            return None;
        }
        if !name.is_empty() {
            // A named node with an explicit anchor defines that particular
            // compass point. Avoid guessing another anchor before measuring.
            let anchor = value(opts, "anchor").unwrap_or("center");
            let key = if anchor == "center" {
                name.into()
            } else {
                format!("{name}.{anchor}")
            };
            if self.points.insert(key, self.shift(p, opts)?).is_some() {
                return None;
            }
        }
        if !body.trim().is_empty() {
            return self.label(p, opts, body, 0.);
        }
        let mut appearance = vec![];
        let mut label = None;
        for part in fields(opts, ',')? {
            if let Some(v) = part.strip_prefix("label=") {
                label = Some(unwrap(v));
            } else if matches!(part, "circle" | "draw" | "")
                || ["fill=", "draw=", "inner sep=", "line width=", "color="]
                    .iter()
                    .any(|v| part.starts_with(v))
            {
                appearance.push(part);
            } else {
                return None;
            }
        }
        let style = appearance.join(",");
        if !has(&style, "circle") {
            return None;
        }
        let pen = nodes::style(self.js, self.src, &style, false)?;
        let inner = self.length(value(&style, "inner sep").unwrap_or("0.3333em"))?;
        let radius = (f64::from(inner) * std::f64::consts::SQRT_2).round() as i32;
        if radius <= 0 {
            return None;
        }
        self.push(format!("circle {} {radius} {pen}", pt(p)?))?;
        if let Some(caption) = label {
            let (extra, caption) = option(caption).unwrap_or(("", caption));
            let (place, txt) = caption.split_once(':')?;
            let dir = direction(place.trim())?;
            let angle = f64::from(dir[1]).atan2(f64::from(dir[0]));
            let distance = f64::from(radius) + f64::from(self.js.space("0.2pt")?);
            let origin = [p[0] + distance * angle.cos(), p[1] + distance * angle.sin()];
            self.label(
                origin,
                &format!("{},{}", place.trim(), extra),
                unwrap(txt),
                0.,
            )?;
        }
        Some(())
    }

    fn route(&mut self, cmd: &str, opts: &str, rest: &str) -> Option<()> {
        let mut pattern = 0;
        let mut head = 0;
        let mut brace = None;
        let mut decorate = false;
        let mut pen = String::new();
        for part in fields(opts, ',')? {
            match part {
                "" | "line cap=round" | "line join=round" => (),
                "draw" | "thick" | "very thick" => write!(&mut pen, ",{part}").ok()?,
                "dashed" => pattern = 1,
                "densely dashed" => pattern = 2,
                "loosely dashed" => pattern = 3,
                "decorate" => decorate = true,
                "->" | "-{Latex}" => head = self.length("4.8pt")?,
                _ if part.starts_with("-{Latex[") => {
                    let body = part.strip_prefix("-{Latex[length=")?.strip_suffix("]}")?;
                    head = self.length(body)?;
                }
                _ if part.starts_with("decoration=") => {
                    let value = unwrap(part.strip_prefix("decoration=")?);
                    let mut height = self.length("2.5pt")?;
                    let mut raise = 0;
                    let mut params = fields(value, ',')?.into_iter();
                    if params.next()? != "brace" {
                        return None;
                    }
                    for param in params {
                        let (key, value) = param.split_once('=')?;
                        match key.trim() {
                            "raise" => raise = self.js.space(value)?,
                            "amplitude" => height = self.length(value)?,
                            _ => return None,
                        }
                    }
                    if height == 0 {
                        return None;
                    }
                    brace = Some((height, raise));
                }
                _ if part.starts_with("draw=")
                    || part.starts_with("line width=")
                    || part.starts_with("color=")
                    || theme::color(self.src, part).is_some() =>
                {
                    write!(&mut pen, ",{part}").ok()?
                }
                _ => return None,
            }
        }
        if decorate != brace.is_some() || decorate && (head > 0 || pattern > 0) {
            return None;
        }
        let stroke = cmd == "draw" || has(&pen, "draw") || value(&pen, "draw").is_some();
        let pen = nodes::style(self.js, self.src, &pen, true)?;
        let (first, mut t) = pair(rest)?;
        let mut a = self.point(first)?;
        let mut segments = 0;
        while !t.trim().is_empty() {
            let path = t.trim_start();
            let mut tail = path
                .strip_prefix("--")
                .or_else(|| path.strip_prefix("to"))?
                .trim_start();
            let label = if let Some(node) = tail.strip_prefix("node") {
                let (spec, body) = option(node).unwrap_or(("", node));
                let (text, after) = group(body)?;
                tail = after;
                Some((spec, text))
            } else {
                None
            };
            let (last, after) = pair(tail)?;
            let b = self.point(last)?;
            if a == b {
                return None;
            }
            let end = after.trim().is_empty();
            if stroke {
                let (start, stop) = (pt(a)?, pt(b)?);
                self.push(if let Some((height, raise)) = brace {
                    format!("brace {start} {stop} {height} {raise} {pen}")
                } else {
                    format!(
                        "trace {start} {stop} {} {pattern} {pen}",
                        if end { head } else { 0 }
                    )
                })?;
            }
            if let Some((spec, body)) = label {
                let spec = self.options(spec)?;
                let pos = num(value(&spec, "pos").unwrap_or("0.5"))?;
                if !(0.0..=1.).contains(&pos) {
                    return None;
                }
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                self.label(
                    [a[0] + dx * pos, a[1] + dy * pos],
                    &spec,
                    body,
                    dy.atan2(dx),
                )?;
            }
            a = b;
            t = after;
            segments += 1;
            if segments > 96 {
                return None;
            }
        }
        (segments > 0).then_some(())
    }
}

pub(in super::super) fn graph(js: &Japanese, src: &str, input: &str) -> Option<nodes::Graph> {
    let body = input
        .strip_prefix(r"\begin{tikzpicture}")?
        .strip_suffix(r"\end{tikzpicture}")?;
    if body.len() > 24000 || !body.contains(r"\coordinate") {
        return None;
    }
    let clean = strip_comments(body);
    let (spec, body) = option(&clean).unwrap_or(("", &clean));
    let mut p = Plot {
        js,
        src,
        units: [f64::from(js.space("1cm")?); 2],
        styles: BTreeMap::new(),
        points: BTreeMap::new(),
        graph: nodes::Graph {
            labels: vec![],
            paths: vec![],
        },
    };
    for part in fields(spec, ',')? {
        if part.is_empty() {
            continue;
        }
        let (k, v) = part.split_once('=')?;
        let v = v.trim();
        match k.trim() {
            "x" => p.units[0] = f64::from(js.space(v)?),
            "y" => p.units[1] = f64::from(js.space(v)?),
            ">" if v == "Latex" => (),
            name => {
                let id = name.strip_suffix("/.style")?;
                let (value, tail) = group(v)?;
                if !tail.is_empty() || value.contains('#') || id.is_empty() || p.styles.len() >= 64
                {
                    return None;
                }
                p.styles.insert(id, value);
            }
        }
    }
    for stmt in fields(body, ';')? {
        if stmt.is_empty() {
            continue;
        }
        let (cmd, t) = command(stmt)?;
        let (opts, rest) = option(t).unwrap_or(("", t));
        let opts = p.options(opts)?;
        match cmd {
            "coordinate" if opts.is_empty() => {
                let (name, tail) = pair(rest)?;
                let (pos, tail) = pair(tail.trim_start().strip_prefix("at")?)?;
                if name.trim().is_empty()
                    || name.len() > 128
                    || !tail.trim().is_empty()
                    || p.points.len() >= 256
                {
                    return None;
                }
                let point = p.point(pos)?;
                if p.points.insert(name.trim().into(), point).is_some() {
                    return None;
                }
            }
            "node" => p.node(&opts, rest)?,
            "draw" | "path" => p.route(cmd, &opts, rest)?,
            _ => return None,
        }
    }
    (!p.graph.labels.is_empty() && !p.graph.paths.is_empty()).then_some(p.graph)
}

#[cfg(test)]
mod tests {
    use super::super::super::{Document, Result};

    #[test]
    fn sloped_math_is_editable_and_unknown_paths_keep_the_entire_picture() -> Result<()> {
        let pic = r"\begin{tikzpicture}
            \coordinate (P) at (0,0);
            \coordinate (Q) at (4,2);
            \draw (P) to (Q);
            \path (P) -- node[sloped,above] {$a+\lambda$} (Q);
            \end{tikzpicture}";
        let parse = |s: &str| {
            let src = format!(r"\documentclass{{jsarticle}}\begin{{document}}{s}\end{{document}}");
            Document::parse(&src, false)
        };
        let doc = parse(pic)?;
        assert!(doc.pending.is_empty());
        let code = doc.markers.join("\n");
        assert!(code.contains(r#"\diagram_paths("trace "#));
        assert!(code.contains("0 -1 -26565") && code.contains(r"\in_text["));
        for path in [
            r"\draw (P) -- (missing);",
            r"\draw (P) -- ;",
            r"\draw (P) unsupported (Q);",
        ] {
            let bad = pic.replace(r"\end{tikzpicture}", &format!(r"{path}\end{{tikzpicture}}"));
            let doc = parse(&bad)?;
            assert!(doc.pending.iter().any(|s| s.contains(path)), "{path}");
            assert!(!doc.markers.iter().any(|s| s.contains("diagram_paths")));
        }
        Ok(())
    }
}
