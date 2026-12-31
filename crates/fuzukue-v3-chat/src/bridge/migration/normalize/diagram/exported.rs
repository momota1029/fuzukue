//! Read the bounded, downward-pointing coordinate system emitted by
//! Yuami's LaTeX panel writer. Reject the entire panel on an unknown item.
use super::{fields, group, label, option, parentheses, verbatim};
use std::fmt::Write;

fn number(raw: &str) -> Option<f64> {
    let n: f64 = raw.trim().parse().ok()?;
    (n.abs() <= 7200.).then_some(n)
}
fn bp(raw: &str) -> Option<f64> {
    number(raw.strip_suffix("bp")?).filter(|n| *n > 0.)
}
fn rounded(n: f64) -> f64 {
    (n * 100_000.).round() / 100_000.
}
fn decimal(n: f64) -> String {
    let n = rounded(n);
    if n == 0. {
        "0".into()
    } else {
        n.to_string()
    }
}
#[derive(Clone, Copy)]
struct Bounds {
    width: f64,
    height: f64,
    inset: f64,
}

fn point(s: &str, bounds: Option<Bounds>) -> Option<(String, &str)> {
    let (pair, tail) = parentheses(s.trim_start())?;
    let (x, y) = pair.split_once(',')?;
    let (x, y) = (rounded(number(x)? * 1000.), rounded(number(y)? * 1000.));
    if let Some(b) = bounds {
        // Check endpoints and anchors, not cubic control points. The
        // latter may be outside the picture even for a valid curve.
        let inside = |v: f64, length: f64| {
            let eps = 16. * f64::EPSILON * length;
            b.inset - eps <= v && v <= length - b.inset + eps
        };
        if !inside(x, b.width) || !inside(y, b.height) {
            return None;
        }
    }
    let (x, y) = (decimal(x), decimal(y));
    Some((format!("pt({x},{y})"), tail.trim_start()))
}
fn color(raw: &str) -> Option<String> {
    let rgb = raw.strip_prefix("{rgb,255:red,")?.strip_suffix('}')?;
    let (r, rest) = rgb.split_once(";green,")?;
    let (g, b) = rest.split_once(";blue,")?;
    let channel = |s: &str| s.parse::<u8>().ok();
    Some(format!(
        "ink({},{},{})",
        channel(r)?,
        channel(g)?,
        channel(b)?
    ))
}

fn path(s: &str, bounds: Bounds) -> Option<String> {
    let (start, mut rest) = point(s, Some(bounds))?;
    let mut points = vec![start];
    let mut curves = Vec::new();
    let mut closed = false;
    while !rest.is_empty() {
        if let Some(next) = rest.strip_prefix("--") {
            if next.trim() == "cycle" {
                closed = true;
                break;
            }
            let (p, next) = point(next, Some(bounds))?;
            points.push(p);
            rest = next;
        } else {
            let (a, next) = point(rest.strip_prefix(".. controls")?, None)?;
            let (b, next) = point(next.strip_prefix("and")?, None)?;
            let (end, next) = point(next.strip_prefix("..")?, Some(bounds))?;
            curves.push((points.len(), a, b));
            points.push(end);
            rest = next;
        }
        if points.len() > 256 {
            return None;
        }
    }
    if points.len() < 2 {
        return None;
    }
    if curves.is_empty() {
        return match (closed, points.len()) {
            (false, 2) => Some(format!("line({},{})", points[0], points[1])),
            (false, _) => Some(format!("polyline([{}])", points.join(","))),
            (true, 2) => None,
            (true, _) => Some(format!("polygon([{}])", points.join(","))),
        };
    }
    if !closed && points.len() == 2 {
        let (_, a, b) = curves.pop()?;
        return Some(format!("bezier({},{a},{b},{})", points[0], points[1]));
    }
    let mut shape = format!("path([move_to({})", points[0]);
    let mut curves = curves.into_iter().peekable();
    for (i, p) in points.iter().enumerate().skip(1) {
        if curves.peek().is_some_and(|c| c.0 == i) {
            let (_, a, b) = curves.next()?;
            write!(shape, ",curve_to({a},{b},{p})").ok()?;
        } else {
            write!(shape, ",line_to({p})").ok()?;
        }
    }
    if closed {
        shape.push_str(",close_path");
    }
    shape.push_str("])");
    Some(shape)
}

fn stroke(options: &str, body: &str, unit: f64, mut bounds: Bounds) -> Option<String> {
    let props = fields(options, ',')?;
    let mut props = props.as_slice();
    let Some(draw) = props.first()?.strip_prefix("draw=") else {
        let [fill] = props else {
            return None;
        };
        let shape = path(body, bounds)?;
        return Some(format!(
            "fill({},{shape})",
            color(fill.strip_prefix("fill=")?)?
        ));
    };
    let length = |v: &str| Some(decimal(bp(v)? * 1000. / unit));
    // TeX serializes the axes and stroke width independently in bp.
    // Validate the exact units we emit, including strokes flush with an edge.
    let width = rounded(bp(props.get(1)?.strip_prefix("line width=")?)? * 1000. / unit);
    if width <= 0. {
        return None;
    }
    bounds.inset = width / 2.;
    let shape = path(body, bounds)?;
    let mut pen = format!("pen(width={width},");
    props = &props[2..];
    if let Some(dash) = props
        .first()
        .and_then(|s| s.strip_prefix("dash pattern=on "))
    {
        let (on, off) = dash.split_once(" off ")?;
        write!(pen, "dash={},gap={},", length(on)?, length(off)?).ok()?;
        props = &props[1..];
    }
    if !props.is_empty() {
        let [fill] = props else {
            return None;
        };
        write!(pen, "fill=just {},", color(fill.strip_prefix("fill=")?)?).ok()?;
    }
    Some(format!("paint({pen}{}),{shape})", color(draw)?))
}

fn node(options: &str, body: &str, bounds: Bounds) -> Option<String> {
    let (anchor, mut tail) = options.strip_prefix("anchor=")?.split_once(',')?;
    let align = match anchor {
        "west" => r#"align="start","#,
        "east" => r#"align="end","#,
        "center" => "",
        _ => return None,
    };
    let mut cmd = format!("text_at({align}");
    if let Some(args) = tail.strip_prefix("rotate=") {
        let (turn, rest) = args.split_once(',')?;
        write!(cmd, "turn={},", decimal(-number(turn)?)).ok()?;
        tail = rest;
    }
    let (scale, ink) = tail
        .strip_prefix("inner sep=0pt,outer sep=0pt,scale=")?
        .split_once(",text=")?;
    let size = number(scale).filter(|n| *n > 0. && *n <= 72.)?;
    let (pt, tail) = point(body.trim_start().strip_prefix("at ")?, Some(bounds))?;
    let (label, tail) = group(tail)?;
    if label.is_empty() || !tail.trim().is_empty() {
        return None;
    }
    let text = verbatim::quoted(&label::decode(label)?, false);
    Some(format!(
        r#"{cmd}size={},ink={},{pt},"{text}")"#,
        decimal(size * 1000.),
        color(ink)?
    ))
}

pub(in super::super) fn panel(args: &str) -> Option<(String, u16, &str)> {
    let (width, args) = group(args)?;
    let (height, args) = group(args)?;
    if width != r"\ifdim\width>\linewidth\linewidth\else\width\fi" || height != "!" {
        return None;
    }
    let (raw, tail) = group(args)?;
    if raw.len() > 65536 {
        return None;
    }
    let wrapper = raw
        .trim()
        .strip_prefix('%')?
        .trim()
        .strip_suffix('%')?
        .trim();
    let (font, s) = group(wrapper.strip_prefix(r"\fontsize")?)?;
    let (pitch, s) = group(s)?;
    let picture = s
        .strip_prefix(r"\selectfont")?
        .trim()
        .strip_prefix(r"\begin{tikzpicture}")?
        .strip_suffix(r"\end{tikzpicture}")?;
    let (axes, body) = option(picture)?;
    let (x, y) = axes
        .strip_prefix("x=")?
        .strip_suffix(",line join=round")?
        .split_once(",y=-")?;
    let unit = bp(x)?;
    let pt = unit * 72.27 / 72.;
    let size = pt.round() as u16;
    if x != y
        || (bp(font)? - unit).abs() > 0.00001
        || (bp(pitch)? - unit * 1.2).abs() > 0.00001
        || !(1..=72).contains(&size)
        || (pt - size as f64).abs() > 0.05
    {
        return None;
    }
    let commands = fields(body, ';')?;
    let [extent, items @ .., ""] = commands.as_slice() else {
        return None;
    };
    if items.is_empty() || items.len() > 512 {
        return None;
    }
    let (dims, rest) = parentheses(extent.strip_prefix(r"\path (0,0) rectangle ")?)?;
    let (w, h) = dims.split_once(',')?;
    let (w, h) = (rounded(number(w)? * 1000.), rounded(number(h)? * 1000.));
    if !rest.is_empty() || w <= 0. || h <= 0. {
        return None;
    }
    let mut out = format!("\\drawing({},{},{{\n", decimal(w), decimal(h));
    let bounds = Bounds {
        width: w,
        height: h,
        inset: 0.,
    };
    for item in items {
        let code = if let Some(s) = item.strip_prefix(r"\path") {
            let (options, body) = option(s)?;
            stroke(options, body, unit, bounds)?
        } else {
            let (options, body) = option(item.strip_prefix(r"\node")?)?;
            node(options, body, bounds)?
        };
        writeln!(out, "    {code}").ok()?;
        if out.len() > 65536 {
            return None;
        }
    }
    out.push_str("})");
    Some((out, size, tail))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARGS: &str = r"{\ifdim\width>\linewidth\linewidth\else\width\fi}{!}{%
    \fontsize{9.96264bp}{11.95517bp}\selectfont
    \begin{tikzpicture}[x=9.9626401bp,y=-9.9626401bp,line join=round]
      \path (0,0) rectangle (6,2);
      \path[draw={rgb,255:red,0;green,10;blue,2},line width=0.3985056bp,dash pattern=on 0.996264bp off 1.992528bp,fill={rgb,255:red,1;green,2;blue,3}]
        (1,1) .. controls (2,1) and (3,1) .. (4,1);
      \node[anchor=east,rotate=90,inner sep=0pt,outer sep=0pt,scale=0.8,text={rgb,255:red,0;green,0;blue,0}] at (4,1) {A\&B};
    \end{tikzpicture}%
    }\bigskip";
    #[test]
    fn panel_converts_relative_dimensions_and_preserves_the_next_command() {
        let (code, n, rest) = panel(ARGS).unwrap();
        assert_eq!(n, 10);
        assert_eq!(rest, r"\bigskip");
        assert!(
            code.contains("width=40,dash=100,gap=200,fill=just ink(1,2,3)"),
            "{code}"
        );
        assert!(code.contains("bezier(pt(1000,1000),pt(2000,1000),pt(3000,1000),pt(4000,1000))"));
        assert!(code.contains(r#"align="end",turn=-90,size=800"#));
        assert!(code.contains(r#""A&B""#));
    }
    #[test]
    fn path_can_touch_the_edge_after_converting_bp_to_drawing_units() {
        let input = ARGS
            .replace("0.3985056bp", "0.79701121bp")
            .replace("(1,1) ..", "(0.04,1) ..");
        assert!(panel(&input).unwrap().0.contains("width=80,"));
        assert!(panel(&input.replace("(0.04,1)", "(0.039,1)")).is_none());
    }
    #[test]
    fn panel_rejects_an_unknown_final_item_instead_of_dropping_it() {
        for (from, to) in [
            ("y=-", "y="),
            ("scale=0.8", "scale=NaN"),
            ("green,10", "green,300"),
            ("rotate=90", "rotate=90,overlay"),
            ("A\\&B", r"\unknown{A}"),
            ("A\\&B", ""),
            ("at (4,1)", "at (7,1)"),
            ("at (4,1)", "at (4,-1)"),
            ("(1,1) ..", "(0,1) .."),
            ("(4,1);", "(4,1);\\draw (0,0)--(1,2);"),
            ("0.3985056bp", "0.3985056pt"),
        ] {
            assert!(panel(&ARGS.replace(from, to)).is_none(), "{to}");
        }
    }
}
