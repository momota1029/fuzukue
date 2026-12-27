//! A conservative TikZ path reader. Only numbers and validated label
//! characters cross into drawing code. Other pictures remain review items.
mod axis;
mod coordinates;
mod expression;
pub(super) use axis::chart;
pub(in super::super) use coordinates::Coordinates;
pub(in super::super) use expression::Curve;

use super::{command, group, option, skip_option};
use std::fmt::Write;

type Point = (f64, f64);
fn scalar(s: &str) -> Option<f64> {
    let x = s.trim().parse::<f64>().ok()?;
    (x.abs() <= 1000.).then_some(x)
}
fn pair(s: &str) -> Option<(Point, &str)> {
    let (xy, tail) = s.trim_start().strip_prefix('(')?.split_once(')')?;
    let (x, y) = xy.split_once(',')?;
    Some(((scalar(x)?, scalar(y)?), tail.trim_start()))
}
fn label(s: &str, mut p: Point) -> Option<(Point, String)> {
    let (opts, t) = option(s).unwrap_or(("", s));
    let (text, t) = group(t)?;
    if !t.trim().is_empty() {
        return None;
    }
    if opts.contains("below") {
        p.1 -= 0.10;
    }
    if opts.contains("above") {
        p.1 += 0.10;
    }
    if opts.contains("left") {
        p.0 -= 0.10;
    }
    if opts.contains("right") {
        p.0 += 0.10;
    }
    let text = text
        .trim_matches('$')
        .replace("{=}", "=")
        .replace(r"\infty", "∞");
    if text.len() > 24
        || !text
            .chars()
            .all(|c| c.is_alphanumeric() || " =+-.,∞".contains(c))
    {
        return None;
    }
    Some((p, text))
}

fn paint_color(name: &str, palette: &str) -> Option<String> {
    let (name, level) = name.split_once('!').unwrap_or((name, "100"));
    if !name.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let v = palette
        .split_once(&format!("\\definecolor{{{name}}}{{HTML}}"))?
        .1;
    let (hex, _) = group(v)?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let level = level.parse::<u32>().ok()?.min(100);
    let channel = |i| {
        u32::from_str_radix(&hex[i..i + 2], 16)
            .ok()
            .map(|x| 255 - (255 - x) * level / 100)
    };
    Some(format!(
        "ink({},{},{})",
        channel(0)?,
        channel(2)?,
        channel(4)?
    ))
}

pub(super) fn drawing(text: &str, preamble: &str) -> Option<String> {
    let raw = text
        .strip_prefix(r"\begin{tikzpicture}")?
        .strip_suffix(r"\end{tikzpicture}")?;
    if !raw.contains(r"\draw") || raw.len() > 10000 {
        return None;
    }
    let mut paths = vec![];
    let mut labels = vec![];
    for step in skip_option(raw)
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (cmd, s) = command(step)?;
        let (opts, s) = option(s).unwrap_or(("", s));
        match cmd {
            "draw" => {
                let (first, mut t) = pair(s)?;
                let mut points = vec![first];
                let mut closed = false;
                while !t.is_empty() {
                    if let Some(after) = t.strip_prefix("--") {
                        if after == "cycle" {
                            closed = true;
                            break;
                        }
                        let (p, rest) = pair(after)?;
                        points.push(p);
                        t = rest;
                    } else if let Some(after) = t.strip_prefix("arc") {
                        let (arc, rest) = after.trim_start().strip_prefix('(')?.split_once(')')?;
                        let mut args = arc.split(':');
                        let a = scalar(args.next()?)?.to_radians();
                        let b = scalar(args.next()?)?.to_radians();
                        let r = scalar(args.next()?)?;
                        if r <= 0. || args.next().is_some() {
                            return None;
                        }
                        let (x, y) = *points.last()?;
                        for i in 1..=20 {
                            let theta = a + (b - a) * f64::from(i) / 20.;
                            points.push((
                                x + r * (theta.cos() - a.cos()),
                                y + r * (theta.sin() - a.sin()),
                            ));
                        }
                        t = rest.trim_start();
                    } else {
                        let after = t.strip_prefix("node")?;
                        labels.push(label(after, *points.last()?)?);
                        break;
                    }
                }
                if points.len() < 2 || paths.len() > 64 {
                    return None;
                }
                let fill = opts.split(',').find_map(|s| s.strip_prefix("fill="));
                if fill.is_some() && !closed {
                    return None;
                }
                let color = if let Some(name) = fill {
                    paint_color(name, preamble)?
                } else {
                    opts.split(',')
                        .find_map(|name| paint_color(name, preamble))
                        .unwrap_or("ink(23,50,77)".into())
                };
                paths.push((points, color, fill.is_some(), closed, opts.contains("->")));
            }
            "node" => {
                let (p, t) = pair(s.trim_start().strip_prefix("at")?)?;
                labels.push(label(&format!("[{opts}]{t}"), p)?);
            }
            _ => return None,
        }
    }
    let mut bounds = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for &(x, y) in paths
        .iter()
        .flat_map(|p| &p.0)
        .chain(labels.iter().map(|p| &p.0))
    {
        bounds = (
            bounds.0.min(x),
            bounds.1.min(y),
            bounds.2.max(x),
            bounds.3.max(y),
        );
    }
    let (x0, y0, x1, y1) = bounds;
    let scale = 7900. / (x1 - x0).max(y1 - y0);
    if !scale.is_finite() || scale <= 0. {
        return None;
    }
    let at = |(x, y): Point| {
        format!(
            "pt({:.0},{:.0})",
            850. + (x - x0) * scale,
            850. + (y1 - y) * scale
        )
    };
    let mut code = String::from("\\drawing(9600,9600,{\n");
    for (points, color, fill, closed, arrow) in paths {
        let coords = points.iter().copied().map(at).collect::<Vec<_>>().join(",");
        if arrow && points.len() == 2 {
            let _ = writeln!(code, "    vector({coords})");
        } else if fill {
            let _ = writeln!(code, "    fill({color},polygon([{coords}]))");
        } else {
            let path = if closed { "polygon" } else { "polyline" };
            let _ = writeln!(code, "    paint(pen(width=70,{color}),{path}([{coords}]))");
        }
    }
    for (p, text) in labels {
        let _ = writeln!(code, "    text_at(size=640,{},\"{text}\")", at(p));
    }
    code.push_str("})");
    Some(code)
}
