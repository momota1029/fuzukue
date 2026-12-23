//! A finite subset of tikz-cd. Retain math at every matrix entry and
//! arrow label. The composer measures those runs before routing edges.
use super::super::jsclasses::decimal;
use super::super::{
    arg, command, group, jsclasses::Dimensions, option, strip_comments, table_rows, Document,
    Result,
};
use super::{loops::fields, theme};
use std::collections::BTreeMap;

struct Grid<'a> {
    x: i32,
    y: i32,
    pad_x: &'a str,
    pad_y: &'a str,
    amp: bool,
}

fn braced(s: &str) -> Option<&str> {
    let (inner, tail) = group(s)?;
    tail.trim().is_empty().then_some(inner.trim())
}

fn sep(js: &Dimensions, s: &str, column: bool) -> Option<i32> {
    let (x, y) = match s {
        "tiny" => ("0.6em", "0.45em"),
        "small" => ("1.2em", "0.9em"),
        "scriptsize" => ("1.8em", "1.35em"),
        "normal" => ("2.4em", "1.8em"),
        "large" => ("3.6em", "2.7em"),
        "huge" => ("4.8em", "3.6em"),
        _ => (s, s),
    };
    js.space(if column { x } else { y }).filter(|&n| n >= 0)
}

impl<'a> Grid<'a> {
    fn read(js: &Dimensions, opts: &'a str) -> Option<Self> {
        let mut grid = Self {
            x: sep(js, "normal", true)?,
            y: sep(js, "normal", false)?,
            pad_x: "1ex",
            pad_y: ".85ex",
            amp: false,
        };
        for part in fields(opts, ',')? {
            if part.is_empty() {
                continue;
            }
            let (k, v) = part.split_once('=')?;
            let v = v.trim();
            match k.trim() {
                "row sep" => grid.y = sep(js, v, false)?,
                "column sep" => grid.x = sep(js, v, true)?,
                "sep" => {
                    grid.x = sep(js, v, true)?;
                    grid.y = sep(js, v, false)?;
                }
                "ampersand replacement" if v == r"\&" => grid.amp = true,
                "cells" | "nodes" => {
                    let inside = braced(v)?;
                    let inside = if let Some(val) = inside.strip_prefix("nodes=") {
                        braced(val)?
                    } else {
                        inside
                    };
                    for kv in fields(inside, ',')? {
                        let (key, val) = kv.split_once('=')?;
                        let val = val.trim();
                        if !(0..=144000).contains(&js.space(val)?) {
                            return None;
                        }
                        match key.trim() {
                            "inner xsep" => grid.pad_x = val,
                            "inner ysep" => grid.pad_y = val,
                            "inner sep" => {
                                grid.pad_x = val;
                                grid.pad_y = val;
                            }
                            _ => return None,
                        }
                    }
                }
                _ => return None,
            }
        }
        Some(grid)
    }
}

struct Caption<'a> {
    text: &'a str,
    swap: bool,
    centered: bool,
    pad: &'a str,
    fill: Option<&'a str>,
}

impl<'a> Caption<'a> {
    fn read(s: &'a str) -> Option<Self> {
        let mut s = s.trim();
        let mut swap = false;
        if let Some(t) = s.strip_suffix('\'') {
            s = t.trim_end();
            swap = true;
        }
        let (text, tail) = s.strip_prefix('"')?.rsplit_once('"')?;
        if text.is_empty() || text.contains(['"', '$']) {
            return None;
        }
        let mut caption = Self {
            text: braced(text).unwrap_or(text),
            swap,
            centered: false,
            pad: "0.5ex",
            fill: None,
        };
        let tail = tail.trim();
        let opts = braced(tail).unwrap_or(tail);
        for item in fields(opts, ',')? {
            match item {
                "" => (),
                "'" | "swap" => caption.swap = true,
                "description" => {
                    caption.centered = true;
                    caption.fill = Some("white");
                }
                _ => {
                    let (k, v) = item.split_once('=')?;
                    match k.trim() {
                        "inner sep" => caption.pad = v.trim(),
                        "fill" => caption.fill = (v.trim() != "none").then(|| v.trim()),
                        _ => return None,
                    }
                }
            }
        }
        Some(caption)
    }
}

struct Arrow<'a> {
    from: (i32, i32),
    to: (i32, i32),
    flags: u8,
    angle: i32,
    shift: i32,
    offset: (i32, i32),
    labels: Vec<Caption<'a>>,
    swap: bool,
    desc: bool,
}

impl<'a> Arrow<'a> {
    fn read(js: &Dimensions, from: (i32, i32), opts: &'a str) -> Option<Self> {
        let mut arrow = Self {
            from,
            to: from,
            flags: 1,
            angle: 0,
            shift: 0,
            offset: (0, 0),
            labels: vec![],
            swap: false,
            desc: false,
        };
        let mut direction = false;
        for part in fields(opts, ',')? {
            match part {
                "" => (),
                "->" | "rightarrow" => arrow.flags = (arrow.flags & 4) | 1,
                "<-" | "leftarrow" => arrow.flags = (arrow.flags & 4) | 2,
                "<->" | "leftrightarrow" => arrow.flags = (arrow.flags & 4) | 3,
                "-" | "no head" => arrow.flags &= 4,
                "dashed" => arrow.flags |= 4,
                "phantom" => arrow.flags = 8,
                "swap" | "'" => arrow.swap = true,
                "description" => arrow.desc = true,
                _ if part.starts_with('"') => arrow.labels.push(Caption::read(part)?),
                _ if !direction
                    && part.len() <= 24
                    && part.bytes().all(|c| b"lrud".contains(&c)) =>
                {
                    direction = true;
                    for ch in part.bytes() {
                        match ch {
                            b'l' => arrow.to.1 -= 1,
                            b'r' => arrow.to.1 += 1,
                            b'u' => arrow.to.0 -= 1,
                            b'd' => arrow.to.0 += 1,
                            _ => return None,
                        }
                    }
                }
                _ => {
                    let (k, v) = part.split_once('=').unwrap_or((part, ""));
                    let v = v.trim();
                    match k.trim() {
                        "xshift" => arrow.offset.0 = js.space(v)?,
                        "yshift" => arrow.offset.1 = -js.space(v)?,
                        "shift left" | "shift right" => {
                            let sign = if k.trim() == "shift left" { 1 } else { -1 };
                            let delta = if let Some(steps) =
                                super::num(if v.is_empty() { "1" } else { v })
                            {
                                (steps * js.space(".56ex")? as f64).round() as i32
                            } else {
                                js.space(v)?
                            };
                            if !(-144000..=144000).contains(&delta) {
                                return None;
                            }
                            arrow.shift = sign * delta;
                        }
                        "bend left" | "bend right" => {
                            let sign = if k.trim() == "bend left" { -1 } else { 1 };
                            let angle = super::num(if v.is_empty() { "30" } else { v })?;
                            if !(-75.0..=75.).contains(&angle) {
                                return None;
                            }
                            arrow.angle = sign * (angle * 1000.).round() as i32;
                        }
                        _ => return None,
                    }
                }
            }
        }
        (direction && arrow.to != from && arrow.labels.len() <= 4).then_some(arrow)
    }
}

// Split arrows only at the top level of a cell. Brace-protected
// ampersands and quoted groups are left to the formula translator.
fn cell<'a>(
    js: &Dimensions,
    raw: &'a str,
    pos: (i32, i32),
    arrows: &mut Vec<Arrow<'a>>,
) -> Option<String> {
    let mut s = raw;
    let mut text = String::new();
    while !s.is_empty() {
        let t = if let Some((name, t)) = command(s) {
            if matches!(name, "ar" | "arrow") {
                let (opts, mut tail) = option(t)?;
                let mut arrow = Arrow::read(js, pos, opts)?;
                while let Some(c @ ('^' | '_')) = tail.trim_start().chars().next() {
                    let (v, next) = arg(&tail.trim_start()[1..])?;
                    if arrow.labels.len() >= 4 {
                        return None;
                    }
                    arrow.labels.push(Caption {
                        text: v,
                        swap: c == '_',
                        centered: false,
                        pad: "0.5ex",
                        fill: None,
                    });
                    tail = next;
                }
                if arrows.len() >= 96 {
                    return None;
                }
                arrows.push(arrow);
                s = tail;
                continue;
            }
            t
        } else if s.starts_with('{') {
            group(s)?.1
        } else {
            &s[s.chars().next()?.len_utf8()..]
        };
        text.push_str(&s[..s.len() - t.len()]);
        s = t;
    }
    let text = text.trim();
    (!text.is_empty() && !text.contains(['$', '"'])).then(|| format!("${text}$"))
}

// All public row / column and endpoint numbers start at one. The
// native writer measures the live labels before routing paths.
struct Diagram {
    opening: String,
    parts: Vec<(String, Option<String>)>,
}
impl Diagram {
    fn write(self, doc: &mut Document, depth: usize) -> Result<()> {
        doc.paragraph();
        doc.emit(self.opening);
        for (cmd, label) in self.parts {
            doc.paragraph();
            doc.emit(cmd);
            if let Some(label) = label {
                doc.emit("[");
                doc.render(&label, depth + 1)?;
                doc.emit("]");
            }
        }
        doc.paragraph();
        doc.emit("}");
        doc.paragraph();
        Ok(())
    }
}

#[derive(Default)]
struct Options(Vec<String>);
impl Options {
    fn add(&mut self, opt: &str) {
        self.0.push(opt.to_owned());
    }
    // Strip rounding noise from "1.2ex" converted via millipoints.
    fn length(&mut self, key: &str, n: f64, default: f64) {
        let n = (1000. * n).round() / 1000.;
        if n != default {
            self.0.push(format!("{key}={}", decimal(n)));
        }
    }
    fn take(&mut self, cmd: &str, ends: Option<(usize, usize)>) -> String {
        if let Some((from, to)) = ends {
            self.0.push(format!("{from}, {to}"));
        }
        let options = std::mem::take(&mut self.0);
        if options.is_empty() {
            format!("\\{cmd}")
        } else {
            format!("\\{cmd}({})", options.join(", "))
        }
    }
}

fn parse(js: &Dimensions, src: &str, input: &str) -> Option<Diagram> {
    if input.len() > 24000 || input.contains('│') {
        return None;
    }
    let clean = strip_comments(input);
    let (opts, content) = option(&clean).unwrap_or(("", &clean));
    let grid = Grid::read(js, opts)?;
    let content = if grid.amp {
        content.replace(r"\&", "&")
    } else {
        content.into()
    };
    let mut parts = vec![];
    let mut index = BTreeMap::new();
    let mut arrows = vec![];
    let em = js.em() * 1000.;
    let ex = |n: i32| f64::from(n) / (em * 0.43055556);
    let scale = js.em() * 72.27 / 72.;
    let mut opt = Options::default();
    opt.length("column_gap", f64::from(grid.x) / em, 2.4);
    opt.length("row_gap", f64::from(grid.y) / em, 1.8);
    opt.length("padding", ex(js.space(grid.pad_x)?), 1.);
    opt.length("vertical", ex(js.space(grid.pad_y)?), 0.85);
    opt.length("em", scale, 10.);
    let opening = opt.take("commute", None) + "{";
    let rows = table_rows(&content);
    for (row, line) in rows.iter().enumerate() {
        for (column, raw) in line.split("　│　").enumerate() {
            if raw.trim().is_empty() {
                continue;
            }
            if row >= 24 || column >= 24 || parts.len() >= 64 {
                return None;
            }
            let pos = (row as i32, column as i32);
            let text = cell(js, raw, pos, &mut arrows)?;
            if text.len() > 1536 || text.contains(r"\begin{") || text.contains(r"\\") {
                return None;
            }
            index.insert(pos, parts.len() + 1);
            parts.push((format!("\\object({}, {})", row + 1, column + 1), Some(text)));
        }
    }
    if arrows.is_empty() {
        return None;
    }
    let mut count = index.len();
    for arrow in arrows {
        let mut ends = Some((*index.get(&arrow.from)?, *index.get(&arrow.to)?));
        let hidden = arrow.flags & 8 != 0;
        let between = hidden
            && arrow.offset == (0, 0)
            && arrow.angle == 0
            && arrow.shift == 0
            && !arrow.labels.is_empty();
        if !between {
            if hidden {
                opt.add(r#"tip="hidden""#);
            } else {
                match arrow.flags & 3 {
                    0 => opt.add(r#"tip="none""#),
                    2 => opt.add(r#"tip="left""#),
                    3 => opt.add(r#"tip="both""#),
                    _ => {}
                }
                if arrow.flags & 4 != 0 {
                    opt.add("dashed=true");
                }
            }
            opt.length("shift", ex(arrow.shift), 0.);
            opt.length("dx", ex(arrow.offset.0), 0.);
            opt.length("dy", ex(arrow.offset.1), 0.);
            opt.length("bend", f64::from(arrow.angle) / 1000., 0.);
        }
        if arrow.labels.is_empty() || (hidden && !between) {
            opt.length("em", scale, 10.);
            parts.push((opt.take("edge", ends.take()), None));
        }
        for caption in arrow.labels {
            count += 1;
            let padding = js.space(caption.pad)?;
            if count > 64
                || !(0..=144000).contains(&padding)
                || caption.text.len() > 1536
                || caption.text.contains(r"\\")
            {
                return None;
            }
            let cmd = if ends.is_none() {
                "arrow_label"
            } else if between {
                "between"
            } else {
                "morphism"
            };
            if cmd != "between" {
                if hidden || arrow.desc || caption.centered {
                    opt.add(r#"side="center""#);
                } else if arrow.swap ^ caption.swap {
                    opt.add(r#"side="right""#);
                }
                if hidden {
                    opt.add("size=10");
                }
            }
            opt.length(
                "padding",
                ex(padding),
                if cmd == "between" { 0. } else { 0.5 },
            );
            opt.length("em", scale, 10.);
            if let Some(color) = caption.fill.or(arrow.desc.then_some("white")) {
                let [r, g, b] = theme::color(src, color)?;
                let fill = i32::from_be_bytes([0, r, g, b]);
                opt.add(&format!("fill={fill}"));
            }
            let text = caption.text;
            parts.push((opt.take(cmd, ends.take()), Some(format!("${text}$"))));
        }
    }
    Some(Diagram { opening, parts })
}

impl Document {
    pub(crate) fn tikz_cd(&mut self, raw: &str, depth: usize) -> Result<()> {
        let body = raw
            .trim()
            .strip_prefix(r"\begin{tikzcd}")
            .and_then(|s| s.strip_suffix(r"\end{tikzcd}"));
        if let Some(plan) = body.and_then(|s| {
            parse(
                self.layout.dimensions()?,
                &self.text[..self.preamble_end],
                s,
            )
        }) {
            plan.write(self, depth)?;
        } else {
            self.unresolved(raw);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_or_unsupported_arrows_require_review_of_the_whole_diagram() -> Result<()> {
        for raw in [
            r#"A \arrow[r] & "#,
            r#"A \arrow[l] & B"#,
            r#"A \arrow[r,unknown] & B"#,
            r#"A \arrow[r,shift left=8000pt] & B"#,
            r#"A \arrow[r,"\alpha"{unrecognized}] & B"#,
        ] {
            let src = format!(
                r"\documentclass{{jsarticle}}\begin{{document}}\begin{{tikzcd}}{raw}\end{{tikzcd}}\end{{document}}"
            );
            let d = Document::parse(&src, false)?;
            assert_eq!(d.pending.len(), 1);
            assert!(d.pending[0].contains(raw));
            assert!(!d.markers.iter().any(|s| s.contains("commute")));
        }
        Ok(())
    }
}
