//! Keep text and math inside a node as ordinary editable paragraphs.
//! Positions reference earlier nodes. The PDF engine measures the final
//! text before resolving positioning keys, paths and edge labels.
use super::super::{command, font, group, jsclasses::Dimensions, option, strip_comments};
pub(in super::super) use super::sketch::Graph;
use super::sketch::{Axes, Call, Pen, Position, CM};
use super::{has, loops, num, theme, BTreeMap, Color};

pub(super) struct Label {
    pub pos: Position,
    pub pen: Pen,
    pub circle: bool,
    pub min: [i32; 2],
    pub wrap: i32,
    pub padding: i32,
    pub color: Option<Color>,
    pub bold: bool,
    pub dashed: bool,
    pub lines: Vec<(u8, i32, String)>,
}
fn point(s: &str) -> Option<(&str, &str)> {
    let (p, t) = super::pair(s)?;
    Some((p.trim(), t.trim_start()))
}

// A later option overrides an earlier one, including settings inherited
// from every node. Do not split commas within a label or a decoration.
pub(super) fn get<'a>(opts: &'a str, key: &str) -> Option<&'a str> {
    loops::fields(opts, ',')?
        .into_iter()
        .rev()
        .filter_map(|s| s.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim())
}
// The standard TikZ styles are assignments to line width, so a later
// style also overrides an explicit width earlier in the option list.
pub(super) fn stroke_width(key: &str) -> Option<&str> {
    Some(match key {
        "ultra thin" => "0.1pt",
        "very thin" => "0.2pt",
        "thin" => "0.4pt",
        "semithick" => "0.6pt",
        "thick" => "0.8pt",
        "very thick" => "1.2pt",
        "ultra thick" => "1.6pt",
        _ => {
            let (name, value) = key.split_once('=')?;
            (name.trim() == "line width").then(|| value.trim())?
        }
    })
}
pub(super) fn style(js: &Dimensions, src: &str, opts: &str, draw: bool) -> Option<Pen> {
    let mut ink = [0; 3];
    let mut width = "0.4pt";
    for name in loops::fields(opts, ',')? {
        if let Some(c) = theme::color(src, name) {
            ink = c;
        }
        if let Some(n) = stroke_width(name) {
            width = n;
        }
    }
    let outline = get(opts, "draw");
    if let Some(v) = outline.filter(|x| *x != "none").or(get(opts, "color")) {
        ink = theme::color(src, v)?;
    }
    let fill = match get(opts, "fill") {
        Some("none") | None => None,
        Some(v) => Some(theme::color(src, v)?),
    };
    let pen = if outline == Some("none") || !draw && !has(opts, "draw") && outline.is_none() {
        0
    } else {
        js.space(width)?
    };
    let radius = if let Some(n) = get(opts, "rounded corners") {
        js.space(n)?
    } else if has(opts, "rounded corners") {
        js.space("4pt")?
    } else {
        0
    };
    if !(0..=12000).contains(&pen) || !(0..=144000).contains(&radius) {
        return None;
    }
    Some(Pen {
        stroke: ink,
        width: pen,
        fill,
        corner: radius,
    })
}

pub(super) fn label(
    js: &Dimensions,
    src: &str,
    pos: Position,
    opts: &str,
    raw: &str,
) -> Option<Label> {
    if raw.is_empty() || raw.contains("\n\n") || raw.contains(r"\begin{") || raw.len() > 3072 {
        return None;
    }
    let dim = |key, default| match get(opts, key) {
        Some(n) => js.space(n),
        None => Some(default),
    };
    let min = [dim("minimum width", 0)?, dim("minimum height", 0)?];
    let wrap = dim("text width", 0)?;
    let padding = dim("inner sep", -1)?;
    if padding < -1 || padding > 144000 || wrap < 0 || min.iter().any(|&n| n < 0) {
        return None;
    }
    let pen = style(js, src, opts, false)?;
    let face = get(opts, "font").unwrap_or("");
    let mut bold = false;
    let mut default = 10;
    let mut rest = face;
    while !rest.trim().is_empty() {
        let (key, t) = command(rest.trim_start())?;
        if key == "bfseries" {
            bold = true;
        } else {
            default = font(key)?;
        }
        rest = t;
    }
    let mut color = None;
    for p in loops::fields(opts, ',')? {
        if let Some(v) = p.strip_prefix("text=").or_else(|| p.strip_prefix("color=")) {
            color = Some(theme::color(src, v)?);
        } else if let Some(rgb) = theme::color(src, p) {
            color = Some(rgb);
        }
    }
    let mut lines = vec![];
    for (i, line) in raw.split(r"\\").enumerate() {
        let s = line.trim();
        let (gap, s) = if i > 0 {
            if let Some((v, t)) = option(s) {
                (js.space(v)?, t.trim())
            } else {
                (0, s)
            }
        } else {
            (0, s)
        };
        let s = if let Some((inner, "")) = group(s) {
            inner.trim()
        } else {
            s
        };
        let (size, txt) =
            if let Some((name, t)) = command(s).filter(|(name, _)| font(name).is_some()) {
                (font(name)?, t.trim())
            } else {
                (default, s)
            };
        if txt.is_empty() || lines.len() >= 12 {
            return None;
        }
        // Indentation at a source newline is not horizontal glue.
        let text = txt.lines().map(str::trim).collect::<Vec<_>>().join(" ");
        lines.push((size, gap, text));
    }
    Some(Label {
        pos,
        pen,
        circle: false,
        min,
        padding,
        wrap,
        lines,
        bold,
        color,
        dashed: has(opts, "dashed"),
    })
}

pub(super) fn expand(raw: &str, defs: &BTreeMap<&str, &str>) -> Option<String> {
    fn visit(
        s: &str,
        defs: &BTreeMap<&str, &str>,
        out: &mut String,
        level: usize,
        left: &mut u32,
    ) -> Option<()> {
        if level > 8 || s.len() > 4096 {
            return None;
        }
        for key in loops::fields(s, ',')? {
            *left = left.checked_sub(1)?;
            if let Some(&v) = defs.get(key) {
                visit(v, defs, out, level + 1, left)?;
            } else if !key.is_empty() {
                if !out.is_empty() {
                    out.push(',');
                }
                out.push_str(key);
                if out.len() > 4096 {
                    return None;
                }
            }
        }
        Some(())
    }
    let mut result = String::new();
    visit(raw, defs, &mut result, 0, &mut 256)?;
    Some(result)
}
fn gaps(js: &Dimensions, s: &str) -> Option<[i32; 2]> {
    let (y, x) = s.split_once(" and ").unwrap_or((s, s));
    Some([js.space(x)?, js.space(y)?])
}

// Limit this route to circles whose diameter is set by minimum size.
// The padded diagonal of a single lower-case math letter or digit
// fits within 2.25 em with TikZ's default 1/3 em inner separation.
fn circle_size(js: &Dimensions, opts: &str, body: &str) -> Option<i32> {
    let symbol = body.trim().strip_prefix('$')?.strip_suffix('$')?.trim();
    let [ch] = symbol.as_bytes() else { return None };
    if !(ch.is_ascii_lowercase() || ch.is_ascii_digit()) || !has(opts, "draw") {
        return None;
    }
    let mut size = None;
    for part in loops::fields(opts, ',')? {
        if matches!(part, "circle" | "draw") {
            continue;
        }
        let (key, value) = part.split_once('=')?;
        if key.trim() != "minimum size" || size.is_some() {
            return None;
        }
        size = Some(js.space(value.trim())?);
    }
    let diameter = size?;
    (diameter >= js.space("2.25em")?).then_some(diameter)
}

const SIDES: [&str; 8] = [
    "right",
    "left",
    "above",
    "below",
    "above right",
    "above left",
    "below right",
    "below left",
];
impl Graph {
    pub(crate) fn parse(js: &Dimensions, src: &str, input: &str) -> Option<Self> {
        let s = input
            .strip_prefix(r"\begin{tikzpicture}")?
            .strip_suffix(r"\end{tikzpicture}")?
            .trim();
        if s.len() > 24000 {
            return None;
        }
        let clean = strip_comments(s);
        let (spec, s) = option(&clean).unwrap_or(("", &clean));
        let mut defs = BTreeMap::new();
        let mut scale = [1.; 2];
        let mut space = gaps(js, "1cm")?;
        for part in loops::fields(spec, ',')? {
            if part.is_empty() || part == ">=stealth" {
                continue;
            }
            let (key, v) = part.split_once('=')?;
            match key.trim() {
                key @ ("scale" | "xscale" | "yscale") => super::scale_axes(&mut scale, key, v)?,
                "node distance" => space = gaps(js, v.trim())?,
                key => {
                    let (body, "") = group(v)? else { return None };
                    if body.contains('#') || defs.len() >= 64 {
                        return None;
                    }
                    defs.insert(key.strip_suffix("/.style")?, body);
                }
            }
        }
        let axes = Axes::new(scale.map(|k| k * js.mag() * CM));
        let coords = |s: &str| {
            let (x, y) = s.split_once(',')?;
            let p = [num(x)? * axes.units[0], -num(y)? * axes.units[1]];
            p.iter().all(|n| n.abs() <= 2_000_000.).then_some(p)
        };
        let mut names = BTreeMap::new();
        let mut labels = vec![];
        let mut paths = vec![];
        let defaults = defs.get("every node").copied().unwrap_or("");
        for step in loops::fields(s, ';')? {
            if step.is_empty() {
                continue;
            }
            let (cmd, t) = command(step)?;
            let (opts, t) = option(t.trim_start()).unwrap_or(("", t));
            let mut raw_opts = if cmd == "node" {
                format!("{defaults},{opts}")
            } else {
                opts.to_owned()
            };
            // Common styles declared outside a picture.
            for key in loops::fields(opts, ',')? {
                if !defs.contains_key(key)
                    && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b' ')
                    && !key.is_empty()
                {
                    if let Some((_, t)) = src.split_once(&format!("{key}/.style=")) {
                        let (v, _) = group(t)?;
                        if v.contains('#') || raw_opts.len() + v.len() > 4096 {
                            return None;
                        }
                        raw_opts.push(',');
                        raw_opts.push_str(v);
                    }
                }
            }
            let opts = expand(&raw_opts, &defs)?;
            let opts = opts.as_str();
            let circle = cmd == "node" && has(opts, "circle");
            if labels.len() >= 64
                || paths.len() >= 96
                || has(opts, "clip")
                || (!circle && opts.contains("circle"))
                || [
                    "scope",
                    "ellipse",
                    "rotate",
                    "double",
                    "opacity",
                    "transform shape",
                    "xshift",
                    "yshift",
                ]
                .iter()
                .any(|s| opts.contains(s))
            {
                return None;
            }
            let mut t = t.trim();
            if cmd == "node" {
                if let Some((name, tail)) = point(t) {
                    if name.contains(',') || names.insert(name, labels.len()).is_some() {
                        return None;
                    }
                    t = tail;
                }
                let mut at = [0., 0.];
                let explicit = t.starts_with("at");
                if let Some(rest) = t.strip_prefix("at") {
                    let (p, tail) = point(rest)?;
                    at = coords(p)?;
                    t = tail;
                }
                let side = match get(opts, "anchor") {
                    None | Some("center") => "center",
                    Some("west") => "right",
                    Some("east") => "left",
                    Some("north") => "below",
                    Some("south") => "above",
                    _ => return None,
                };
                let mut placement = Position::Pin(at, side, 0.);
                for key in SIDES {
                    if let Some(v) = get(opts, key) {
                        if explicit {
                            return None;
                        }
                        let (d, name) = v.split_once("of ")?;
                        let mut gap = if d.trim().is_empty() {
                            space
                        } else {
                            gaps(js, d.trim())?
                        };
                        if key.contains(' ')
                            && !d.contains(" and ")
                            && (!d.trim().is_empty() || space[0] == space[1])
                        {
                            gap = gap.map(|n| {
                                (f64::from(n) * std::f64::consts::FRAC_1_SQRT_2).round() as i32
                            });
                        }
                        let index = *names.get(name.trim())?;
                        if index >= labels.len() {
                            return None;
                        }
                        placement = Position::Relative(index, key, gap);
                    } else if has(opts, key) {
                        placement = Position::Pin(at, key, 0.);
                    }
                }
                let (body, "") = group(t)? else { return None };
                let mut node = label(js, src, placement, opts, body)?;
                if circle {
                    if !explicit {
                        return None;
                    }
                    node.circle = true;
                    node.min[0] = circle_size(js, opts, body)?;
                }
                labels.push(node);
            } else if cmd == "draw" {
                let (a, t) = point(t)?;
                let pen = style(js, src, opts, true)?;
                if let Some(t) = t.strip_prefix("rectangle") {
                    let (b, "") = point(t)? else { return None };
                    paths.push(axes.shape(Call::new("panel"), &[coords(a)?, coords(b)?], pen));
                    continue;
                }
                let (angle, t) = if let Some(t) = t.strip_prefix("--") {
                    (0, t)
                } else {
                    let t = t.strip_prefix("to")?.trim();
                    // The bend may be set on the path or on the individual
                    // "to" operation. A straight "--" never uses it.
                    let (opt, tail) = option(t).unwrap_or((opts, t));
                    if has(opt, "clip") {
                        return None;
                    }
                    let n = match (get(opt, "bend left"), get(opt, "bend right")) {
                        (Some(raw), None) => -num(raw)?,
                        (None, Some(raw)) => num(raw)?,
                        (None, None) if t.starts_with('(') => 0.,
                        _ => return None,
                    };
                    if n.abs() > 75. {
                        return None;
                    }
                    ((1000. * n).round() as i32, tail)
                };
                let t = if let Some(t) = t.trim_start().strip_prefix("node") {
                    let (opt, t) = option(t.trim_start()).unwrap_or(("", t));
                    let opt = expand(&format!("{defaults},{opt}"), &defs)?;
                    let mut sides = SIDES.into_iter().filter(|s| has(&opt, s));
                    let side = sides.next().unwrap_or("center");
                    if sides.next().is_some()
                        || side.contains(' ')
                        || has(&opt, "circle")
                        || has(&opt, "clip")
                        || SIDES.iter().any(|s| get(&opt, s).is_some())
                        || get(&opt, "pos").is_some()
                    {
                        return None;
                    }
                    let (body, t) = group(t)?;
                    labels.push(label(
                        js,
                        src,
                        Position::Along(paths.len(), side),
                        &opt,
                        body,
                    )?);
                    t
                } else {
                    t
                };
                let (b, "") = point(t)? else { return None };
                let i = names.get(a)?;
                let j = names.get(b)?;
                if i == j {
                    return None;
                }
                let mut call = Call::new("connector");
                let end =
                    opts.contains("->") || opts.contains("-{Stealth") || opts.contains("-stealth");
                match (opts.contains("<-"), end) {
                    (true, true) => call.string("arrow", "both"),
                    (true, false) => call.string("arrow", "start"),
                    (false, true) => call.string("arrow", "end"),
                    _ => (),
                }
                call.flag(
                    "stealth",
                    has(spec, ">=stealth")
                        || opts.contains("-stealth")
                        || opts.contains("-{Stealth"),
                );
                call.flag("dashed", has(opts, "dashed"));
                if has(opts, "decorate") {
                    if !opts.contains("decoration={snake") {
                        return None;
                    }
                    call.flag("wave", true);
                }
                if angle != 0 {
                    call.option("bend", f64::from(angle) / 1000.);
                }
                if pen.fill.is_some() || pen.corner != 0 {
                    return None;
                }
                call.paint(pen, false);
                paths.push(call.finish(format!("{}, {}", i + 1, j + 1)));
            } else {
                return None;
            }
        }
        if labels.len() < 2 || paths.is_empty() {
            return None;
        }
        Some(Self {
            axes,
            labels,
            paths,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Document, Result};
    use super::{Dimensions, Graph};

    const PICTURE: &str = r"\begin{tikzpicture}[>=stealth,scale=1.05]
      \node[circle,draw,minimum size=8mm] (a) at (0,1.8) {$a$};
      \node[draw,circle,minimum size=8mm] (b) at (-1.8,0) {$b$};
      \draw[->,bend left=12] (b) to node[left] {$0.1$} (a);
      \draw[->] (a) to[bend right=10] (b);
      \node at (0,-.65) {legend};
    \end{tikzpicture}";

    #[test]
    fn circle_pins_scale_coordinates_without_scaling_node_diameters() -> Result<()> {
        let source =
            format!(r"\documentclass[11pt]{{jsbook}}\begin{{document}}{PICTURE}\end{{document}}");
        let doc = Document::parse(&source, false)?;
        let code = doc.markers.join("\n");
        assert!(doc.pending.is_empty(), "{:?}", doc.pending);
        assert!(
            code.contains(r"\sketch(x=1.05, y=1.05, scale=1.095)"),
            "{code}"
        );
        assert_eq!(
            code.matches(r"\pin(circle=true, min_width=0.8, ").count(),
            2,
            "{code}"
        );
        assert!(code.contains(r"\pin(circle=true, min_width=0.8, (0, 1.8))"));
        assert!(!code.contains("corner=") && !code.contains("min_height="));
        assert!(code.contains(r"\pin((0, -0.65))"), "{code}");
        assert!(code.contains("bend=-12, 2, 1)") && code.contains("bend=10, 1, 2)"));
        assert!(code.contains(r#"\on_connector(side="left", 1)"#));
        assert!(doc.text.contains("legend"));
        Ok(())
    }

    #[test]
    fn rectangular_pins_and_straight_segments_keep_their_styles() -> Result<()> {
        let doc = Document::parse(
            r"\documentclass{jsarticle}
            \begin{document}
            \begin{tikzpicture}
              \node[draw,rounded corners=4pt,minimum width=2cm,minimum height=1cm] (a) at (0,0) {start};
              \node (b) at (3,0) {end};
              \draw[bend left=25] (a) -- (b);
              \draw[bend left=25] (b) to[bend right=10] (a);
              \draw[every node/.style={red,bend left=30,thick}] (a) to (b);
            \end{tikzpicture}
            \end{document}",
            false,
        )?;
        let code = doc.markers.join("\n");
        assert!(
            code.contains(r"\pin(width=0.4, corner=4, min_width=2, min_height=1, (0, 0))"),
            "{code}"
        );
        assert!(code.contains(r"\pin((3, 0))") && !code.contains("circle="));
        assert_eq!(code.matches(r"\connector(1, 2)").count(), 2, "{code}");
        assert!(code.contains(r"\connector(bend=10, 2, 1)"), "{code}");
        Ok(())
    }

    #[test]
    fn unsupported_circles_and_clipping_do_not_become_circle_pins() {
        let js = Dimensions::article(360., 540., 10.);
        for input in [
            PICTURE.replace("$a$", "$a_1$"),
            PICTURE.replace("$a$", "multiword label"),
            PICTURE.replace("8mm", "3mm"),
            PICTURE.replace("8mm", "8mm,inner sep=4pt"),
            PICTURE.replace("node[left]", "node[left,circle,draw]"),
            PICTURE.replace("to[bend", "to[clip,bend"),
            PICTURE.replace(r"\draw[->]", r"\draw[clip,->]"),
            PICTURE.replace(r"\node at", r"\clip (0,0) rectangle (1,1); \node at"),
        ] {
            assert!(Graph::parse(&js, "", &input).is_none(), "{input}");
        }
    }
}
