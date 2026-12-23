//! A zero-sized LaTeX picture is an overlay. Its origin is the first
//! baseline of the page. Keep rotated and upright columns as live text,
//! with the original anchors, instead of drawing individual glyph paths.
use super::super::super::{arg, environments, font};
use super::super::sketch::decimal;
use super::*;

const MM: f64 = 72. / 25.4;
fn fmt(n: f64) -> String {
    decimal(n, 1000. * MM)
}

// Only expand literal, braced arguments of existing definitions. Do
// not interpret assignments, call TeX, or follow a computed file name.
fn expand(
    doc: &Document,
    mut s: &str,
    out: &mut String,
    depth: usize,
    left: &mut usize,
) -> Option<()> {
    if depth > 24 || s.len() > 32768 {
        return None;
    }
    while !s.is_empty() {
        if out.len() > 65536 {
            return None;
        }
        let Some((cmd, t)) = command(s) else {
            let len = s.find('\\').unwrap_or(s.len());
            if len == 0 {
                return None;
            }
            out.push_str(&s[..len]);
            s = &s[len..];
            continue;
        };
        *left = left.checked_sub(1)?;
        let (cmd, t) = if cmd == "csname" {
            let (key, rest) = t.split_once(r"\endcsname")?;
            let k = key.trim();
            if k.len() > 96
                || !k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'@')
                || !doc.macros.contains_key(k)
            {
                return None;
            }
            (k, rest)
        } else {
            (cmd, t)
        };
        let Some((n, template)) = doc.macros.get(cmd) else {
            // Preserve the lexical boundary of unexpanded TeX commands.
            out.push('\\');
            out.push_str(cmd);
            s = t;
            continue;
        };
        if *n > 9 || template.len() > 16384 {
            return None;
        }
        let mut args = vec![];
        s = t;
        if let Some(default) = doc.defaults.get(cmd) {
            let (a, t) = option(s).unwrap_or((default, s));
            args.push(a);
            s = t;
        }
        while args.len() < *n {
            let (a, t) = arg(s)?;
            args.push(a);
            s = t;
        }
        let next = environments::substitute(template, &args)?;
        expand(doc, &next, out, depth + 1, left)?;
    }
    Some(())
}

struct Column {
    at: [f64; 2],
    anchor: &'static str,
    size: u8,
    bold: bool,
    align: bool,
    length: Option<f64>,
    rotation: bool,
    parts: Vec<Part>,
}

enum Part {
    Text(String),
    Group(String),
    Space,
}

fn dimension(js: &Dimensions, s: &str) -> Option<f64> {
    js.space(s).map(|v| f64::from(v) / 1000. / MM)
}

fn column(js: &Dimensions, mut at: [f64; 2], s: &str) -> Option<Column> {
    let t = s.trim_start().strip_prefix(r"\makebox")?;
    let (size, t) = super::super::pair(t)?;
    let (w, h) = size.split_once(',')?;
    if w.trim() != "0" || h.trim() != "0" {
        return None;
    }
    let (anchor, t) = option(t).unwrap_or(("c", t));
    let anchor = match anchor {
        "t" => "below",
        "b" => "above",
        "c" | "" => "center",
        "l" => "right",
        "r" => "left",
        _ => return None,
    };
    let (mut body, t) = group(t)?;
    if !t.trim().is_empty() {
        return None;
    }
    // Zero-width alignment boxes are often used to move text between
    // neighbouring spine columns without changing the common origin.
    for _ in 0..4 {
        let text = body.trim();
        if let Some(t) = text.strip_prefix(r"\makebox") {
            let ("0pt", t) = option(t)? else {
                return None;
            };
            let ("l" | "c", t) = option(t)? else {
                return None;
            };
            let (inner, "") = group(t)? else {
                return None;
            };
            body = inner;
        } else if let Some(t) = text.strip_prefix(r"\hspace") {
            let (gap, t) = group(t.strip_prefix('*').unwrap_or(t))?;
            at[0] += dimension(js, gap)?;
            body = t;
        } else {
            break;
        }
    }
    let mut rotation = false;
    let mut length = None;
    body = body.trim();
    if let Some(t) = body.strip_prefix(r"\rotatebox") {
        let ("origin=c", t) = option(t).unwrap_or(("origin=c", t)) else {
            return None;
        };
        let ("-90", t) = group(t)? else {
            return None;
        };
        let (text, "") = group(t)? else {
            return None;
        };
        body = text.trim();
        if let Some(t) = body.strip_prefix(r"\hbox") {
            let (text, "") = group(t)? else {
                return None;
            };
            body = text.trim();
        }
        rotation = true;
    } else if let Some(t) = body.strip_prefix(r"\parbox<t>") {
        let (len, t) = group(t)?;
        length = Some(dimension(js, len).filter(|v| *v > 0.)?);
        let (text, "") = group(t)? else {
            return None;
        };
        body = text.trim();
    }
    let mut bold = false;
    let mut size = 10;
    let mut align = false;
    while let Some((cmd, t)) = command(body) {
        match cmd {
            "centering" => align = true,
            "bfseries" => bold = true,
            "selectfont" => (),
            "fontsize" => {
                let (n, t) = group(t)?;
                let (_, t) = group(t)?;
                let scale = points(n)? * js.mag() / js.em() * 10.;
                if !(5.0..=48.0).contains(&scale) {
                    return None;
                }
                size = scale.round() as u8;
                body = t.trim_start();
                continue;
            }
            _ => {
                if let Some(n) = font(cmd) {
                    size = n;
                } else {
                    break;
                }
            }
        }
        body = t.trim_start();
    }
    body = body.trim_end().strip_suffix(r"\par").unwrap_or(body).trim();
    let mut parts = vec![];
    while !body.is_empty() {
        if let Some(t) = body.strip_prefix(r"\rensuji") {
            let (chunk, t) = group(t)?;
            if chunk.is_empty() || chunk.len() > 36 || !chunk.chars().all(|c| c.is_alphanumeric()) {
                return None;
            }
            parts.push(Part::Group(chunk.into()));
            body = t;
        } else if let Some(t) = body.strip_prefix(r"\hspace") {
            let ("1zw", t) = group(t)? else {
                return None;
            };
            body = t;
            parts.push(Part::Space);
        } else if length.is_some() {
            let n = body.find('\\').unwrap_or(body.len());
            if n == 0 {
                return None;
            }
            let text = body[..n].trim();
            if !text.is_empty() {
                parts.push(Part::Text(text.into()));
            }
            body = &body[n..];
        } else {
            if body.contains(r"\begin{") || body.contains(r"\put") || body.contains(r"\makebox") {
                return None;
            }
            parts.push(Part::Text(body.into()));
            break;
        }
    }
    if parts.is_empty() || at.iter().any(|x| x.abs() > 700.) {
        return None;
    }
    Some(Column {
        at,
        anchor,
        size,
        bold,
        align,
        length,
        rotation,
        parts,
    })
}

fn parse(doc: &Document, s: &str, js: &Dimensions) -> Option<Vec<Column>> {
    let cfg = doc.picture;
    let (size, s) = cfg.pair(s)?;
    if size != (0., 0.) {
        return None;
    }
    let (offset, s) = if s.trim_start().starts_with('(') {
        cfg.pair(s)?
    } else {
        ((0., 0.), s)
    };
    let mut text = String::new();
    expand(doc, s, &mut text, 0, &mut 1024)?;
    let mut s = text.as_str();
    let dim = |n: &str| {
        let mut t = n.trim();
        let mut sign = 1.;
        while let Some(c) = t.chars().next().filter(|c| matches!(c, '-' | '+')) {
            if c == '-' {
                sign *= -1.;
            }
            t = t[1..].trim_start();
        }
        Some(sign * cfg.length(t)?)
    };
    let scale = if cfg.absolute { 1. } else { js.mag() };
    let mut columns = vec![];
    let mut count = 0;
    while !s.trim_start().is_empty() {
        let ("put", t) = command(s.trim_start())? else {
            return None;
        };
        let (xy, t) = super::super::pair(t)?;
        let (x, y) = xy.split_once(',')?;
        let at = [
            (dim(x)? - offset.0) * scale / MM,
            (dim(y)? - offset.1) * scale / MM,
        ];
        let (body, t) = group(t)?;
        let v = column(js, at, body)?;
        count += if v.length.is_some() {
            v.parts
                .iter()
                .map(|part| match part {
                    Part::Text(t) => t.chars().count(),
                    _ => 1,
                })
                .sum::<usize>()
        } else {
            1
        };
        if count > 96 {
            return None;
        }
        columns.push(v);
        s = t;
    }
    (!columns.is_empty()).then_some(columns)
}

pub(super) fn render(doc: &mut Document, s: &str, depth: usize) -> Result<bool> {
    let Some(js) = doc.layout.js.as_ref() else {
        return Ok(false);
    };
    let Some(columns) = parse(doc, s, js) else {
        return Ok(false);
    };
    let zw = js.zw() / MM;
    let top = 1.38 * zw;
    let w = js.measure / MM;
    let h = js.depth / MM - top;
    if h < 1. || h > 700. || w > 700. {
        return Ok(false);
    }
    doc.paragraph();
    doc.emit(format!(
        r#"\sketch(unit="mm", canvas=({}, {}), top={}){{"#,
        fmt(w),
        fmt(h),
        fmt(top)
    ));
    for col in columns {
        let mut c = Call::new(if col.length.is_some() {
            "vertical_at"
        } else {
            "pin"
        });
        if col.size != 10 {
            c.option("size", col.size);
        }
        if let Some(len) = col.length {
            if col.anchor != "below" {
                c.string("side", col.anchor);
            }
            if !col.align {
                c.string("align", "top");
            }
            let relative = match col.size {
                14 => 1.44,
                17 => 1.728,
                20 => 2.074,
                22 => 2.488,
                n => f64::from(n) / 10.,
            };
            c.option("step", fmt(zw * relative));
            c.option("height", fmt(len));
        } else {
            let mut side = col.anchor;
            if col.rotation {
                c.option("turn", 90);
                side = match side {
                    "below" => "right",
                    "above" => "left",
                    "left" => "below",
                    "right" => "above",
                    _ => "center",
                };
            }
            if side != "center" {
                c.string("side", side);
            }
            c.option("padding", 0);
        }
        doc.paragraph();
        doc.emit(c.finish(format!("({}, {})", fmt(col.at[0]), fmt(col.at[1]))) + "[");
        if col.bold {
            doc.emit(r"\strong[");
        }
        for v in col.parts {
            match v {
                Part::Text(t) => doc.render(&t, depth + 1)?,
                Part::Group(t) => {
                    doc.emit(r"\tcy[");
                    doc.render(&t, depth + 1)?;
                    doc.emit("]");
                }
                Part::Space => doc.text.push('　'),
            }
        }
        if col.bold {
            doc.emit("]");
        }
        doc.emit("]");
    }
    doc.paragraph();
    doc.emit("}");
    doc.paragraph();
    doc.notes.insert(
        "大きさが 0 の picture を版面基準の図に変換。縦組み、縦中横、回転文字の配置を確認".into(),
    );
    Ok(true)
}
