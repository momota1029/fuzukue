//! Keep text and math inside a node as ordinary editable paragraphs.
//! Positions reference earlier nodes. The PDF engine measures the final
//! text before resolving positioning keys, paths and edge labels.
use super::super::{
    command, font, group, jsclasses::Japanese, math, option, strip_comments, Document, Result,
};
use super::{has, loops, num, styles, theme, value, BTreeMap};

pub(super) struct Label {
    spec: String,
    lines: Vec<(u8, String)>,
}

pub(crate) struct Graph {
    pub(super) labels: Vec<Label>,
    pub(super) paths: Vec<String>,
}

fn point(s: &str) -> Option<(&str, &str)> {
    let (p, tail) = s.trim_start().strip_prefix('(')?.split_once(')')?;
    Some((p.trim(), tail.trim_start()))
}

fn coords(s: &str, scale: f64) -> Option<(i32, i32)> {
    let (x, y) = s.split_once(',')?;
    let length = |v: &str| {
        let cm = num(v)? * scale;
        (cm.abs() < 60.).then_some((cm * 72000. / 2.54).round() as i32)
    };
    Some((length(x)?, -length(y)?))
}

fn pigment(src: &str, s: &str) -> Option<i32> {
    let [r, g, b] = theme::color(src, s)?;
    Some(i32::from_be_bytes([0, r, g, b]))
}

pub(super) fn style(js: &Japanese, src: &str, opts: &str, draw: bool) -> Option<String> {
    let mut ink = 0;
    for name in opts.split(',').map(str::trim) {
        if let Some(c) = pigment(src, name) {
            ink = c;
        }
    }
    if let Some(v) = value(opts, "draw").or(value(opts, "color")) {
        ink = pigment(src, v)?;
    }
    let fill = if let Some(v) = value(opts, "fill") {
        pigment(src, v)?
    } else {
        -1
    };
    let pen = if !draw && !has(opts, "draw") && value(opts, "draw").is_none() {
        0
    } else if let Some(n) = value(opts, "line width") {
        js.space(n)?
    } else if has(opts, "thick") {
        js.space("0.8pt")?
    } else if has(opts, "very thick") {
        js.space("1.2pt")?
    } else {
        js.space("0.4pt")?
    };
    let radius = if let Some(n) = value(opts, "rounded corners") {
        js.space(n)?
    } else if has(opts, "rounded corners") {
        js.space("4pt")?
    } else {
        0
    };
    if !(0..=12000).contains(&pen) || !(0..=144000).contains(&radius) {
        return None;
    }
    Some(format!("{radius} {pen} {ink} {fill}"))
}

pub(super) fn label(
    js: &Japanese,
    src: &str,
    where_: String,
    opts: &str,
    raw: &str,
) -> Option<Label> {
    if raw.is_empty() || raw.contains("\n\n") || raw.contains(r"\begin{") || raw.len() > 1536 {
        return None;
    }
    let dim = |key, default| match value(opts, key) {
        Some(n) => js.space(n),
        None => Some(default),
    };
    let w = dim("minimum width", 0)?;
    let h = dim("minimum height", 0)?;
    let pad = dim("inner sep", -1)?;
    let pen = style(js, src, opts, false)?;
    let mut spec = format!("{where_} {w} {h} {pad} {pen}");
    let mut lines = vec![];
    let default = match value(opts, "font") {
        Some(s) => font(command(s)?.0)?,
        None => 10,
    };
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
        spec.push_str(&format!(" {size} {gap}"));
        lines.push((size, txt.to_owned()));
    }
    Some(Label { spec, lines })
}

impl Graph {
    pub(crate) fn parse(js: &Japanese, src: &str, input: &str) -> Option<Self> {
        let s = input
            .strip_prefix(r"\begin{tikzpicture}")?
            .strip_suffix(r"\end{tikzpicture}")?
            .trim();
        if s.len() > 12000 {
            return None;
        }
        let (spec, s) = option(s).unwrap_or(("", s));
        for part in loops::fields(spec, ',')? {
            if !part.is_empty()
                && !part.contains("/.style=")
                && !part.starts_with("scale=")
                && !part.starts_with("node distance=")
                && part != ">=stealth"
            {
                return None;
            }
        }
        let scale = match value(spec, "scale") {
            Some(v) => num(v)?,
            None => 1.,
        };
        if !(0.05..=12.).contains(&scale) {
            return None;
        }
        let space = js.space(value(spec, "node distance").unwrap_or("1cm"))?;
        let mut names = BTreeMap::new();
        let mut labels = vec![];
        let mut paths = vec![];
        let clean = strip_comments(s);
        for step in loops::fields(&clean, ';')? {
            if step.is_empty() {
                continue;
            }
            let (cmd, t) = command(step)?;
            let (opts, t) = option(t.trim_start()).unwrap_or(("", t));
            let opts = styles(opts, spec, src)?;
            let opts = opts.as_str();
            if labels.len() >= 64
                || paths.len() >= 96
                || [
                    "scope",
                    "circle",
                    "ellipse",
                    "text width",
                    "rotate",
                    "anchor=north",
                    "anchor=south",
                    "double",
                    "opacity",
                    "transform shape",
                ]
                .iter()
                .any(|key| opts.contains(key))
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
                let mut placement = "at 0 0".to_string();
                if let Some(rest) = t.strip_prefix("at") {
                    let (point, tail) = point(rest)?;
                    let (x, y) = coords(point, scale)?;
                    let mode = match value(opts, "anchor") {
                        None | Some("center") => "at",
                        Some("west") => "west",
                        Some("east") => "east",
                        _ => return None,
                    };
                    placement = format!("{mode} {x} {y}");
                    t = tail;
                } else {
                    for key in ["right", "left", "above", "below"] {
                        if let Some(v) = value(opts, key) {
                            let (d, name) = v.split_once("of ")?;
                            let gap = if d.trim().is_empty() {
                                space
                            } else {
                                js.space(d.trim())?
                            };
                            let index = names.get(name.trim())?;
                            if *index >= labels.len() {
                                return None;
                            }
                            placement = format!("{key} {index} {gap}");
                        }
                    }
                }
                let (body, "") = group(t)? else {
                    return None;
                };
                labels.push(label(js, src, placement, opts, body)?);
            } else if cmd == "draw" {
                let (a, t) = point(t)?;
                let style = style(js, src, opts, true)?;
                if let Some(t) = t.strip_prefix("rectangle") {
                    let (b, "") = point(t)? else {
                        return None;
                    };
                    let (x, y) = coords(a, scale)?;
                    let (u, v) = coords(b, scale)?;
                    paths.push(format!("box {x} {y} {u} {v} {style}"));
                    continue;
                }
                let (angle, t) = if let Some(t) = t.strip_prefix("--") {
                    (0, t)
                } else if let Some(t) = t
                    .strip_prefix("to")
                    .filter(|s| s.trim_start().starts_with('('))
                {
                    (0, t)
                } else {
                    let t = t.strip_prefix("to")?.trim();
                    let (opt, tail) = option(t)?;
                    let n = if let Some(raw) = value(opt, "bend right") {
                        num(raw)?
                    } else {
                        -num(value(opt, "bend left")?)?
                    };
                    if n.abs() > 75. {
                        return None;
                    }
                    ((1000. * n).round() as i32, tail)
                };
                let t = if let Some(t) = t.trim_start().strip_prefix("node") {
                    let (side, t) = option(t.trim_start())?;
                    if !matches!(side, "above" | "below") {
                        return None;
                    }
                    let (body, t) = group(t)?;
                    labels.push(label(
                        js,
                        src,
                        format!("label{} {} 0", side, paths.len()),
                        "",
                        body,
                    )?);
                    t
                } else {
                    t
                };
                let (b, "") = point(t)? else {
                    return None;
                };
                let i = names.get(a)?;
                let j = names.get(b)?;
                if i == j {
                    return None;
                }
                let flags = u8::from(
                    opts.contains("->") || opts.contains("-{Stealth}") || opts.contains("-stealth"),
                ) + 2 * u8::from(opts.contains("<-"))
                    + 4 * u8::from(has(opts, "dashed"));
                let line = if has(spec, ">=stealth") || opts.contains("-stealth") {
                    "stealth"
                } else {
                    "line"
                };
                paths.push(format!("{line} {i} {j} {flags} {angle} {style}"));
            } else {
                return None;
            }
        }
        if labels.len() < 2 || paths.is_empty() {
            return None;
        }
        Some(Self { labels, paths })
    }

    pub(crate) fn write(self, doc: &mut Document, depth: usize) -> Result<()> {
        doc.paragraph();
        doc.emit(format!("\\tex_graph(\"{}\"){{", self.paths.join("|")));
        let prior = doc.body_face;
        for node in self.labels {
            doc.paragraph();
            doc.emit(format!("\\tex_node(\"{}\"){{", node.spec));
            for (size, src) in node.lines {
                doc.paragraph();
                let inline = math(&src)
                    .is_some_and(|(open, _, _, t)| matches!(open, "$" | r"\(") && t.is_empty());
                if inline {
                    // Set the design size before typesetting the formula.
                    // Scaling only the finished box would retain cmmi10's
                    // advances on a script-sized edge label.
                    if size == 10 {
                        doc.emit(r"\tex_inline[");
                    } else {
                        doc.emit(format!("\\tex_size({size})["));
                    }
                }
                doc.render(&src, depth + 1)?;
                if inline {
                    doc.emit("]");
                }
                if doc.body_face != prior {
                    doc.set_body_face(prior);
                }
            }
            doc.paragraph();
            doc.emit("}");
        }
        doc.paragraph();
        doc.emit("}");
        doc.paragraph();
        Ok(())
    }
}

pub(crate) const HELPERS: &str = r#"my tex_graph(paths: str, d: _ -> [typography] rows) =
    my body = fragment d
    rows {items:[tex_signal ("graph " + paths)] + body.items + [tex_signal "endgraph"],}
my tex_node(spec: str, d: _ -> [typography] rows) =
    my body = fragment d
    rows {items:[tex_signal ("node " + spec)] + body.items,}
"#;
