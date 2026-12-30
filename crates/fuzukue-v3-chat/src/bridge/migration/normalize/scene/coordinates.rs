//! Coordinate drawings with live text, including labels along sloping lines.
//! Reject an unknown command before emitting anything from the picture.
mod paths;
use super::super::{command, group, jsclasses::Dimensions, option, strip_comments};
use super::sketch::{pt, Axes, Call, Graph, Point, Position, CM};
use super::{has, loops::fields, nodes, num, pair, theme, BTreeMap};
use nodes::get;

fn valid(p: Point) -> Option<Point> {
    p.iter().all(|x| x.abs() <= 2_000_000.).then_some(p)
}
fn side(name: &str) -> Option<&'static str> {
    Some(match name {
        "left" | "east" => "left",
        "right" | "west" => "right",
        "above" | "south" => "above",
        "below" | "north" => "below",
        "above left" | "south east" => "above left",
        "above right" | "south west" => "above right",
        "below left" | "north east" => "below left",
        "below right" | "north west" => "below right",
        "center" => "center",
        _ => return None,
    })
}
fn direction(s: &str) -> Point {
    let x = if s.contains("left") {
        -1.
    } else if s.contains("right") {
        1.
    } else {
        0.
    };
    let y = if s.contains("above") {
        -1.
    } else if s.contains("below") {
        1.
    } else {
        0.
    };
    [x, y]
}
fn unwrap(s: &str) -> &str {
    group(s)
        .filter(|(_, t)| t.trim().is_empty())
        .map_or(s, |x| x.0)
}

#[derive(Clone, Copy)]
enum Endpoint {
    Point(Point),
    Anchor(usize, &'static str),
}
struct Plot<'a> {
    js: &'a Dimensions,
    src: &'a str,
    styles: BTreeMap<&'a str, &'a str>,
    defaults: String,
    scale: [f64; 2],
    points: BTreeMap<String, Point>,
    named: BTreeMap<String, usize>,
    graph: Graph,
}
impl Plot<'_> {
    fn length(&self, s: &str) -> Option<i32> {
        self.js.space(s).filter(|n| (0..=144_000).contains(n))
    }
    fn coord(&self, s: &str, i: usize) -> Option<f64> {
        let s = s.trim();
        if s.starts_with('{') {
            let (expr, tail) = group(s)?;
            if !tail.trim().is_empty() {
                return None;
            }
            return Some(super::calc::eval(expr, None)? * self.graph.axes.units[i]);
        }
        num(s)
            // A \foreach variable can expand to e.g. (2-0.5, -0.4).
            .or_else(|| super::calc::eval(s, None))
            .map(|x| x * self.graph.axes.units[i])
            // Explicit dimensions bypass the x/y basis, but a scale on
            // the picture still transforms coordinates and circle radii.
            .or_else(|| self.js.space(s).map(|n| f64::from(n) * self.scale[i]))
    }
    fn point(&self, name: &str) -> Option<Point> {
        let (spec, name) = option(name).unwrap_or(("", name));
        if fields(spec, ',')?
            .iter()
            .any(|s| !s.is_empty() && !s.starts_with("xshift=") && !s.starts_with("yshift="))
        {
            return None;
        }
        let p = if let Some(&p) = self.points.get(name.trim()) {
            p
        } else if let Some((angle, r)) = name.split_once(':') {
            let (sin, cos) = super::polar(angle)?;
            [cos * self.coord(r, 0)?, -sin * self.coord(r, 1)?]
        } else {
            let (x, y) = name.split_once(',')?;
            [self.coord(x, 0)?, -self.coord(y, 1)?]
        };
        self.shift(p, spec)
    }
    fn endpoint(&self, name: &str) -> Option<Endpoint> {
        if let Some(p) = self.point(name) {
            return Some(Endpoint::Point(p));
        }
        let (name, anchor) = name.trim().rsplit_once('.')?;
        let edge = match anchor {
            "west" => "left",
            "east" => "right",
            "north" => "above",
            "south" => "below",
            _ => return None,
        };
        Some(Endpoint::Anchor(*self.named.get(name)?, edge))
    }
    fn shift(&self, mut p: Point, opts: &str) -> Option<Point> {
        if let Some(v) = get(opts, "xshift") {
            p[0] += f64::from(self.js.space(v)?);
        }
        if let Some(v) = get(opts, "yshift") {
            p[1] -= f64::from(self.js.space(v)?);
        }
        valid(p)
    }
    fn label(
        &mut self,
        mut p: Point,
        opts: &str,
        body: &str,
        angle: f64,
        path_color: Option<[u8; 3]>,
    ) -> Option<()> {
        let opts = format!("{},{}", self.defaults, opts);
        let mut dir = "center";
        for part in fields(&opts, ',')? {
            match part {
                "" | "draw" | "midway" | "sloped" | "rounded corners" | "align=center"
                | "dashed" => (),
                s if !s.contains('=') && nodes::stroke_width(s).is_some() => (),
                s if side(s).is_some() => dir = side(s)?,
                s if theme::color(self.src, s).is_some() => (),
                _ => {
                    let (key, v) = part.split_once('=')?;
                    match key.trim() {
                        "anchor" => dir = side(v.trim())?,
                        "fill" | "draw" | "color" | "text" | "font" | "xshift" | "yshift"
                        | "pos" => (),
                        "inner sep" | "rounded corners" | "minimum width" | "minimum height"
                        | "text width" | "line width" => {
                            self.js.space(v)?;
                        }
                        name => {
                            dir = side(name)?;
                            let [x, y] = direction(dir);
                            let gap = f64::from(self.js.space(v)?);
                            p = [p[0] + x * gap, p[1] + y * gap];
                        }
                    }
                }
            }
        }
        if body.trim().is_empty() || self.graph.labels.len() >= 64 {
            return None;
        }
        let deg = if has(&opts, "sloped") {
            let deg = angle.to_degrees();
            if deg > 90. {
                deg - 180.
            } else if deg < -90. {
                deg + 180.
            } else {
                deg
            }
        } else {
            0.
        };
        let at = Position::Pin(self.shift(p, &opts)?, dir, deg);
        let mut label = nodes::label(self.js, self.src, at, &opts, body.trim())?;
        label.color = label.color.or(path_color);
        self.graph.labels.push(label);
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
        let (after, t) = option(t).unwrap_or(("", t));
        let opts = nodes::expand(&format!("{opts},{after}"), &self.styles)?;
        let (body, tail) = group(t)?;
        if !tail.trim().is_empty() {
            return None;
        }
        if !name.is_empty() {
            let effective = format!("{},{}", self.defaults, opts);
            let anchor = get(&effective, "anchor").unwrap_or("center");
            let key = if anchor == "center" {
                name.into()
            } else {
                format!("{name}.{anchor}")
            };
            let p = self.shift(p, &effective)?;
            if self.points.insert(key, p).is_some() {
                return None;
            }
            if !body.trim().is_empty()
                && self
                    .named
                    .insert(name.to_owned(), self.graph.labels.len())
                    .is_some()
            {
                return None;
            }
        }
        if !body.trim().is_empty() {
            return self.label(p, &opts, body, 0., None);
        }
        let mut appearance = vec![];
        let mut label = None;
        for part in fields(&opts, ',')? {
            if let Some(v) = part.strip_prefix("label=") {
                label = Some(unwrap(v));
            } else if matches!(part, "circle" | "draw" | "rounded corners" | "")
                || [
                    "fill=",
                    "draw=",
                    "inner sep=",
                    "line width=",
                    "color=",
                    "minimum width=",
                    "minimum height=",
                    "rounded corners=",
                ]
                .iter()
                .any(|v| part.starts_with(v))
            {
                appearance.push(part);
            } else {
                return None;
            }
        }
        let style = appearance.join(",");
        let pen = nodes::style(self.js, self.src, &style, false)?;
        let axes = self.graph.axes;
        if !has(&style, "circle") {
            if label.is_some() {
                return None;
            }
            let x = f64::from(self.length(get(&style, "minimum width")?)?) * 0.5;
            let y = f64::from(self.length(get(&style, "minimum height")?)?) * 0.5;
            if x == 0. || y == 0. {
                return None;
            }
            return self.push(axes.shape(
                Call::new("panel"),
                &[valid([p[0] - x, p[1] - y])?, valid([p[0] + x, p[1] + y])?],
                pen,
            ));
        }
        let inner = self.length(get(&style, "inner sep").unwrap_or("0.3333em"))?;
        let radius = (f64::from(inner) * std::f64::consts::SQRT_2).round() as i32;
        if radius <= 0 {
            return None;
        }
        let mut call = Call::new("ring");
        call.paint(pen, false);
        self.push(call.finish(format!("{}, {}", axes.at(p), pt(radius))))?;
        if let Some(caption) = label {
            let (extra, caption) = option(caption).unwrap_or(("", caption));
            let (place, txt) = caption.split_once(':')?;
            let [x, y] = direction(side(place.trim())?);
            let angle = y.atan2(x);
            let d = f64::from(radius) + f64::from(self.js.space("0.2pt")?);
            let origin = [p[0] + d * angle.cos(), p[1] + d * angle.sin()];
            self.label(
                origin,
                &format!("{},{}", place.trim(), extra),
                unwrap(txt),
                0.,
                None,
            )?;
        }
        Some(())
    }
}
pub(in super::super) fn graph(js: &Dimensions, src: &str, input: &str) -> Option<Graph> {
    let body = input
        .strip_prefix(r"\begin{tikzpicture}")?
        .strip_suffix(r"\end{tikzpicture}")?;
    if body.len() > 24000 {
        return None;
    }
    let clean = strip_comments(body);
    let (spec, body) = option(&clean).unwrap_or(("", &clean));
    let expanded;
    let body = if body.contains(r"\foreach") {
        expanded = super::loops::expand(body)?;
        expanded.as_str()
    } else {
        body
    };
    let mut axes = Axes::new([js.mag() * CM; 2]);
    let mut scale = [1.; 2];
    let mut styles = BTreeMap::new();
    let mut defaults = String::new();
    for part in fields(spec, ',')? {
        if part.is_empty() {
            continue;
        }
        let (k, v) = part.split_once('=')?;
        let v = v.trim();
        match k.trim() {
            "x" => axes.units[0] = js.axis(v)?,
            "y" => axes.units[1] = js.axis(v)?,
            key @ ("scale" | "xscale" | "yscale") => super::scale_axes(&mut scale, key, v)?,
            ">" if matches!(v, "Latex" | "Stealth") => (),
            "font" => defaults = format!("font={v}"),
            name => {
                let id = name.strip_suffix("/.style")?;
                let (value, tail) = group(v)?;
                if !tail.trim().is_empty()
                    || value.contains('#')
                    || id.is_empty()
                    || styles.len() >= 64
                {
                    return None;
                }
                styles.insert(id, value);
            }
        }
    }
    if axes.units.iter().any(|n| *n < 10.) {
        return None;
    }
    for (u, factor) in axes.units.iter_mut().zip(scale) {
        *u *= factor;
    }
    if let Some(s) = styles.get("every node") {
        defaults = nodes::expand(&format!("{defaults},{s}"), &styles)?;
    }
    let mut p = Plot {
        js,
        src,
        styles,
        defaults,
        scale,
        points: BTreeMap::new(),
        named: BTreeMap::new(),
        graph: Graph {
            axes,
            labels: vec![],
            paths: vec![],
        },
    };
    for stmt in fields(body, ';')? {
        if stmt.is_empty() {
            continue;
        }
        let (cmd, t) = command(stmt)?;
        let (opts, rest) = option(t).unwrap_or(("", t));
        let opts = nodes::expand(opts, &p.styles)?;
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
            "draw" | "path" | "fill" | "filldraw" => p.route(cmd, &opts, rest)?,
            _ => return None,
        }
    }
    // A sketch reserves its own box even when none of its paths has a
    // node. Keep the original units, stroke and colour in that case.
    (!p.graph.paths.is_empty()).then_some(p.graph)
}

#[cfg(test)]
mod tests {
    use super::super::super::{Document, Result};

    #[test]
    fn named_strokes_and_colored_fraction_labels_stay_in_the_sketch() -> Result<()> {
        let doc = Document::parse(
            r"\documentclass[uplatex,dvipdfmx,nomag*,11pt]{jsarticle}
\definecolor{ink}{RGB}{18,52,81}
\definecolor{blueink}{RGB}{34,92,143}
\begin{document}
\begin{tikzpicture}[x=1.06cm,y=.83cm]
\foreach \u/\lab in {0/Q,7/D}{
  \draw[ink,thin] (\u-2.45,0)--(\u+2.45,0);
  \foreach \i in {-2,...,2} \draw[ink] (\u+\i,.065)--(\u+\i,-.065) node[below,text=red,font=\small] {$\i$};
  \node[ink] at (\u-2.83,.36) {$\lab$};
}
\foreach \i in {-1,1}{\fill[blueink] (\i,0) circle (3.8pt) node[above=3pt] {$\frac12$};}
\draw[thick,line width=1pt,semithick] (0,1)--(7,1);
\draw[ultra thick,line width = 1.5pt] (0,2)--(7,2);
\end{tikzpicture}
\end{document}",
            false,
        )?;
        let code = doc.markers.join("\n");
        assert!(code.contains(r"\sketch("), "{code}");
        assert_eq!(code.matches(r"\textcolor(34,92,143)").count(), 2, "{code}");
        assert_eq!(code.matches(r"\textcolor(255,0,0)").count(), 10);
        assert!(code.contains("width=0.6"), "{code}");
        assert!(code.contains("width=1.5"), "{code}");
        assert!(!code.contains("text_at("));
        Ok(())
    }

    #[test]
    fn braced_coordinates_with_closed_strokes_keep_their_units_and_labels() -> Result<()> {
        let src = r"\documentclass{jsarticle}
          \begin{document}
          \begin{tikzpicture}[scale=1.25,>=Stealth]
            \draw[->] (-2,0) -- (2,0) node[right] {$b_i(x)$};
            \draw[thick,red,dashed] ({sqrt(2)},0) -- (0,{sqrt(2)})
              -- ({-sqrt(2)},0) -- (0,{-sqrt(2)}) -- cycle;
            \fill[blue] ({sqrt(2)},0) circle (1.6pt);
            \node[red,above right] at ({sqrt(2)},0) {頂点};
          \end{tikzpicture}
          \end{document}";
        let doc = Document::parse(src, false)?;
        let code = doc.markers.join("\n");
        assert!(doc.pending.is_empty(), "{:?}", doc.pending);
        assert!(
            code.contains(r"\sketch(") && doc.text.contains("頂点"),
            "{code}"
        );
        assert_eq!(code.matches(r#"pattern="dashed""#).count(), 4, "{code}");
        assert!(code.contains("(0, -1.4142), (1.4142, 0)"), "{code}");
        assert!(
            code.contains(r"\ring(") && code.contains("1.4142, 0), 2)"),
            "{code}"
        );
        Ok(())
    }

    #[test]
    fn scaled_axes_keep_coordinates_and_text_in_the_source_units() -> Result<()> {
        let src = r"\documentclass[11pt]{jsarticle}
          \usepackage[truedimen,margin=23mm]{geometry}
          \newif\ifnotes\notestrue
          \begin{document}
          \begin{tikzpicture}[xscale=0.55,yscale=0.5]
            \fill[gray!25] (0,0) rectangle (2,4);
            \draw (0,0)--(0,4)--(1,4)--(1,3)--(3,3)--(3,1.5)--(4,1.5)--(4,1)--(5,1)--(5,0)--cycle;
            \draw[gray] (0,3)--(3,3);
            \draw[dashed,thick] (2,-0.3)--(2,4.4) node[above]{\footnotesize $N$};
            \foreach \i in {1,...,5} \node[font=\scriptsize] at (\i-0.5,-0.4) {$\lambda_{\i}$};
            \draw[<-] (3.1,2.25)--(3.8,2.6) node[right,font=\scriptsize]{layer $3$};
          \end{tikzpicture}
          \end{document}";
        let doc = Document::parse(src, false)?;
        let code = doc.markers.join("\n");
        assert!(doc.pending.is_empty(), "{:?}", doc.pending);
        assert!(
            code.contains(r"\sketch(x=0.55, y=0.5, scale=1.095)"),
            "{code}"
        );
        assert!(code.contains("(4.5, -0.4)"), "{code}");
        assert!(code.contains("(3.8, 2.6), (3.1, 2.25)"), "{code}");
        assert!(
            code.contains(r#"side="right", size=7, (3.8, 2.6)"#),
            "{code}"
        );
        assert!(doc.text.contains("layer"));
        Ok(())
    }

    #[test]
    fn scaled_axes_transform_radii_and_explicit_dimensions_once() -> Result<()> {
        let src = r"\documentclass{jsarticle}
          \begin{document}
          \begin{tikzpicture}[scale=2,yscale=.25,xscale=.5]
            \draw (0,0) circle (2cm);
            \draw (1cm,2cm)--(2,1);
          \end{tikzpicture}
          \end{document}";
        let doc = Document::parse(src, false)?;
        let code = doc.markers.join("\n");
        assert!(code.contains(r"\sketch(y=0.5)"), "{code}");
        assert!(
            code.contains(r"\oval(") && code.contains("(2, 2)"),
            "{code}"
        );
        assert!(code.contains("(1, 2), (2, 1)"), "{code}");
        Ok(())
    }

    #[test]
    fn malformed_components_or_ambiguous_closure_reject_the_whole_picture() {
        let js = super::Dimensions::article(360., 550., 10.);
        for path in [
            "(0,0) -- ({sqrt(-1)},0)",
            "(0,0) -- ({sqrt(3)}junk,0)",
            "(0,0) -- ({sqrt(1/0)},0)",
            "(0,0) -- ({sqrt(2},0)",
            "(0,0) -- cycle",
            "(0,0) -- (0,1) -- (1,1) -- cycle trailing",
            "[shorten >=2pt] (0,0) -- (0,1) -- (1,1) -- cycle",
        ] {
            let pic = format!(
                r"\begin{{tikzpicture}}\draw{path};\node at (0,0) {{A}};\end{{tikzpicture}}"
            );
            assert!(super::graph(&js, "", &pic).is_none(), "{path}");
        }
    }

    #[test]
    fn polar_paths_shorten_the_ink_but_keep_the_node_on_the_original_line() -> Result<()> {
        let src = r"\documentclass{amsart}
            \begin{document}
            \begin{tikzpicture}[scale=0.8, every node/.style={font=\small}]
              \coordinate (O) at (0,0);
              \coordinate (A) at (150:2);
              \fill (A) circle (1pt) node[below left=2pt] {tip};
              \draw[->,shorten >=3pt] (O) -- (A) node[pos=0.25,above,sloped] {$x+\lambda$};
              \draw[shorten <=2pt] (0,0)--(0,2) node[midway,right] {middle};
            \end{tikzpicture}
            \end{document}";
        let doc = Document::parse(src, false)?;
        let code = doc.markers.join("\n");
        assert!(doc.pending.is_empty(), "{:?}", doc.pending);
        assert!(code.contains(r"\sketch("), "{code}");
        assert!(
            code.contains(r"\ring(width=0, fill=(0, 0, 0), (-1.73205, 1), 0.8)"),
            "{code}"
        );
        assert!(
            code.contains(r"\segment(arrow=4.8, (0, 0), (-1.6179, 0.9341))"),
            "{code}"
        );
        assert!(
            code.contains(r#"side="above", turn=30, size=9, (-0.433, 0.25)"#),
            "{code}"
        );
        assert!(code.contains(r#"side="below left", size=9"#), "{code}");
        assert!(code.contains(r#"side="right", size=9, (0, 1)"#), "{code}");
        assert!(code.contains(r"\segment((0, 0.0879), (0, 2))"), "{code}");
        Ok(())
    }

    #[test]
    fn shorten_requires_an_unambiguous_segment() {
        let js = super::Dimensions::article(360., 550., 10.);
        let plot = |path: &str| {
            let pic = format!(
                r"\begin{{tikzpicture}}[x=2cm,y=1cm]
                 \draw[shorten >=2pt,shorten <=1pt] {path};
                 \node at (0,0) {{origin}};
                 \end{{tikzpicture}}"
            );
            super::graph(&js, "", &pic)
        };
        assert!(plot("(0,0) -- (90:1cm)").is_some());
        assert!(plot("(0,0) to (-120:1)").is_some());
        for path in [
            "(0,0) -- (NaN:1)",
            "(0,0) -- (0:0)",
            "(0,0) -- (0:2pt)",
            "(0,0) -- (2,1) -- (4,0)",
            "(0,0) .. controls (0,1) and (2,1) .. (2,0)",
            "(0,0) |- (2,1)",
            "(0,0) circle (1pt) node {a--b}",
            "plot coordinates {(0,0) (2,1)} -- plot coordinates {(1,0) (2,0)}",
        ] {
            assert!(plot(path).is_none(), "{path}");
        }
    }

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
        assert!(code.contains(r"\segment((0, 0), (4, 2))"), "{code}");
        assert!(
            code.contains(r#"\pin(side="above", turn=-26.565, (2, 1))"#),
            "{code}"
        );
        for path in [
            r"\draw (P) -- (missing);",
            r"\draw (P) -- ;",
            r"\draw (P) unsupported (Q);",
        ] {
            let bad = pic.replace(r"\end{tikzpicture}", &format!(r"{path}\end{{tikzpicture}}"));
            let doc = parse(&bad)?;
            assert!(doc.pending.iter().any(|s| s.contains(path)), "{path}");
            assert!(!doc.markers.iter().any(|s| s.contains(r"\sketch")));
        }
        Ok(())
    }
}
