//! Horizontal Japanese classes. Keep TeX dimensions in PDF points until the
//! legacy integer text grid is emitted. The typesetter can use the unrounded
//! measure, JFM em, baseline skip and top skip alongside that grid.
//!
//! Derived from jsclasses.dtx (2025-04-27), "大きさの指定", "レイアウト".
//! Also follows ltjsclasses' scaled dimensions and BXjscls' geometry
//! postprocessing (whole-zw-lines, textwidth limit, top skip).
//! Source dimensions only. Nothing here opens or executes a .cls or .tex file.
use super::{group, layout::points, option, skip_option, strip_comments, theme};
use std::fmt::Write;

const PT: f64 = 72. / 72.27;
const MM: f64 = 72. / 25.4;
const JA: f64 = 0.924690;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Class {
    Article,
    Book,
    Report,
}

#[derive(Debug)]
pub(super) struct Japanese {
    pub class: Class,
    pub english: bool,
    pub xe: bool,
    pub columns: bool,
    pub secnumdepth: i8,
    pub abstract_name: String,
    pub paragraph_mark: String,
    pub proof_name: Option<String>,
    pub width: f64,
    pub height: f64,
    pub left: f64,
    pub top: f64,
    pub measure: f64,
    pub depth: f64,
    pub leading: f64,
    pub indent: f64,
    pub body: f64,
    pub title: f64,
    pub link: [u8; 3],
    pub settings: String,
    pub guide: Option<String>,
    foot_keys: Vec<String>,
    units: Units,
}

#[test]
fn footer_links_are_outside_the_reference_coordinates() {
    let mut js = Japanese::read(
        r"\documentclass{jsarticle}
\fancyfoot[L]{\hyperref[proof]{Proof}}",
        "",
    )
    .unwrap();
    let guide = "g1.01010101010101010101010101010101|0.0.1.50.10.5";
    js.guide = Some(guide.into());
    let mut helpers = String::new();
    js.helpers(&mut helpers, &[], &serde_json::json!({"items":[]}), "");
    assert!(helpers.contains(&format!(" links=- guides={guide}\"")));
}

fn scale(option: &str) -> Option<f64> {
    Some(match option {
        "8pt" => 0.833,
        "9pt" => 0.913,
        "10pt" => 1.,
        "11pt" => 1.095,
        "12pt" => 1.2,
        "14pt" => 1.44,
        "17pt" => 1.728,
        "20pt" => 2.,
        "21pt" => 2.074,
        "25pt" => 2.488,
        "30pt" => 2.986,
        "36pt" => 3.583,
        "43pt" => 4.3,
        "12Q" => 0.923,
        "14Q" => 1.077,
        "10ptj" => 1.085,
        "10.5ptj" => 1.139,
        "11ptj" => 1.194,
        "12ptj" => 1.302,
        _ => return None,
    })
}

fn paper(option: &str) -> Option<(f64, f64)> {
    let (w, h) = match option {
        "a3paper" => (297., 420.),
        "a4paper" => (210., 297.),
        "a5paper" => (148., 210.),
        "a6paper" => (105., 148.),
        "b4paper" => (257., 364.),
        "b5paper" => (182., 257.),
        "b6paper" => (128., 182.),
        "letterpaper" => return Some((612., 792.)),
        "legalpaper" => return Some((612., 1008.)),
        _ => return None,
    };
    Some((w * MM, h * MM))
}

// The geometry package re-reads paper options (ISO B vs JS' JIS B)
// when it is loaded. Its own paper lengths are subject to \mag.
fn stock(option: &str) -> Option<(f64, f64)> {
    let name = option.strip_prefix("paper=").unwrap_or(option);
    let (w, h) = match name {
        "b4paper" => (250., 353.),
        "b5paper" => (176., 250.),
        "b6paper" => (125., 176.),
        "b4j" => (257., 364.),
        "b5j" => (182., 257.),
        "b6j" => (128., 182.),
        _ => return paper(name),
    };
    Some((w * MM, h * MM))
}

fn geom_options(s: &str) -> impl Iterator<Item = &str> {
    let mut level = 0usize;
    s.split(move |c| match c {
        '{' => {
            level += 1;
            false
        }
        '}' => {
            level = level.saturating_sub(1);
            false
        }
        ',' => level == 0,
        _ => false,
    })
    .map(str::trim)
}

fn setting<'a>(s: &'a str, cmd: &str, name: &str) -> Option<&'a str> {
    s.split(cmd)
        .skip(1)
        .filter_map(group)
        .filter(|(k, _)| k.trim() == name)
        .filter_map(|(_, rest)| group(rest))
        .map(|(value, _)| value)
        .last()
}

fn definition<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    s.split(r"\newcommand")
        .skip(1)
        .filter_map(group)
        .find(|(k, _)| k.trim() == name)
        .and_then(|(_, rest)| group(skip_option(rest)))
        .map(|(body, _)| body)
}

// s follows a display delimiter. A single end of line continues
// the preceding paragraph. Comments consume their own end of line.
pub(super) fn new_paragraph(mut s: &str) -> bool {
    let mut newline = false;
    loop {
        s = s.trim_start_matches([' ', '\t', '\r']);
        if let Some(t) = s.strip_prefix('\n') {
            if newline {
                return true;
            }
            newline = true;
            s = t;
        } else if s.starts_with('%') {
            let Some((_, t)) = s.split_once('\n') else {
                return false;
            };
            s = t;
        } else {
            return super::command(s).is_some_and(|(name, _)| name == "par");
        }
    }
}

/// pTeX ignores the endline after a full-width Japanese character.
/// An empty line, on the other hand, ends the paragraph.
pub(super) fn after_control_word(s: &str) -> &str {
    let t = s.trim_start_matches([' ', '\t', '\r']);
    if let Some(line) = t.strip_prefix('\n') {
        let rest = line.trim_start_matches([' ', '\t', '\r']);
        if !rest.starts_with('\n') {
            return rest;
        }
    }
    t
}

pub(super) fn japanese(c: char) -> bool {
    matches!(c,'\u{3000}'..='\u{30ff}'|'\u{3400}'..='\u{9fff}'|'\u{f900}'..='\u{faff}'|'\u{ff01}'..='\u{ff60}'|'\u{20000}'..='\u{323af}')
}

fn number(n: &str) -> Option<f64> {
    let v = n.trim().parse::<f64>().ok()?;
    v.is_finite().then_some(v)
}

// In usemag, TeX's explicit lengths are scaled by the DVI magnification.
// With nomag or nomag*, only the class dimensions and font sizes scale.
#[derive(Debug)]
struct Units {
    mag: f64,
    em: f64,
    zw: f64,
}

impl Units {
    fn length(&self, text: &str) -> Option<f64> {
        let s = text.split_ascii_whitespace().next()?;
        for (end, factor) in [
            ("zw", self.zw),
            ("em", self.em),
            ("ex", self.em * 0.43055556),
        ] {
            if let Some(d) = s.strip_suffix(end) {
                return number(d).map(|n| n * factor).filter(|v| v.is_finite());
            }
        }
        if let Some((n, unit)) = s.split_once("true") {
            return points(&format!("{n}{unit}"));
        }
        points(s).map(|v| v * self.mag).filter(|v| v.is_finite())
    }
}

fn gap(u: &Units, s: &str, name: &str) -> f64 {
    s.split_once(name)
        .and_then(|(_, rest)| group(rest))
        .and_then(|(v, _)| u.length(v))
        .filter(|v| (0.0..=144.).contains(v))
        .unwrap_or(0.)
}

// The settings are single, whitespace-delimited fields in a Yumark string.
// Leave visible Japanese words editable. Exclude escapes, quotes, control
// characters and percent-encoded text supplied by the input.
pub(super) fn literal(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 512
        || value.contains(['{', '}', '\\', '$', '#', '%', '"'])
        || value.chars().any(char::is_control)
    {
        return None;
    }
    Some(value.replace(' ', "\u{a0}"))
}

/// Resolve literal, previously declared counters even inside a running
/// head. Unsupported commands must never be copied into a Yumark string.
pub(super) fn running_mark(
    mut s: &str,
    claims: &std::collections::BTreeMap<String, usize>,
) -> Option<String> {
    let mut out = String::new();
    while let Some((before, tail)) = s.split_once(r"\ref") {
        let (key, rest) = group(tail.strip_prefix('*').unwrap_or(tail))?;
        write!(out, "{before}{}", claims.get(key)?).ok()?;
        s = rest;
    }
    out.push_str(s);
    text(&out)
}

fn text(mut s: &str) -> Option<String> {
    while let Some((cmd, tail)) = super::command(s.trim_start()) {
        s = match cmd {
            "small" | "sffamily" | "gtfamily" | "bfseries" | "footnotesize" => tail,
            "textcolor" => group(group(tail)?.1)?.0,
            _ => break,
        };
    }
    let mut out = String::new();
    while !s.is_empty() {
        if let Some(tail) = s.strip_prefix(r"$\ell^1$") {
            out.push_str("ℓ¹");
            s = tail;
            continue;
        }
        if let Some((cmd, tail)) = super::command(s) {
            match cmd {
                "hyperref" => {
                    let (label, tail) = group(skip_option(tail))?;
                    out.push_str(label);
                    s = tail;
                }
                "quad" | "qquad" => {
                    out.push('\u{2003}');
                    if cmd == "qquad" {
                        out.push('\u{2003}');
                    }
                    s = tail.trim_start();
                }
                _ => return None,
            }
        } else {
            let ch = s.chars().next()?;
            out.push(ch);
            s = &s[ch.len_utf8()..];
        }
    }
    literal(&out)
}

fn furniture(settings: &mut String, s: &str) {
    for (token, key) in [
        (r"\fancyhead[L]", "left_head"),
        (r"\fancyhead[R]", "right_head"),
        (r"\fancyfoot[L]", "left_foot"),
    ] {
        if let Some((content, _)) = s.split_once(token).and_then(|(_, t)| group(t)) {
            if let Some(encoded) = text(content) {
                write!(settings, " {key}={encoded}").unwrap();
            }
        }
    }
    for name in ["ink", "muted", "blueink", "mint", "teal"] {
        if let Some([r, g, b]) = theme::color(s, name) {
            write!(settings, " {name}={r:02x}{g:02x}{b:02x}").unwrap();
        }
    }
}

/// Index macros use an optional page column, a formula, a description,
/// and references aligned by \hfill. Read column widths from the macro
/// itself so that the same layout survives changes to paper or margins.
pub(super) fn index_columns(body: &str) -> Option<(u16, u16, u16)> {
    let mut page = 0;
    let mut symbol = None;
    let mut tail = 0;
    for rest in body.split(r"\makebox").skip(1) {
        let (length, rest) = option(rest)?;
        let (align, rest) = option(rest).unwrap_or(("", rest));
        let (content, _) = group(rest)?;
        let fraction = |unit: &str, hi: f64| {
            number(length.trim().strip_suffix(unit)?)
                .filter(|v| *v > 0. && *v <= hi)
                .map(|v| (v * 1000.).round() as u16)
        };
        if align == "r" {
            tail = fraction("em", 12.)?;
        } else if align == "l" {
            if content.contains("$#2$") {
                symbol = fraction(r"\linewidth", 0.9);
            } else if symbol.is_none() && content.contains("#1") {
                page = fraction(r"\linewidth", 0.3)?;
            }
        }
    }
    let symbol = symbol?;
    (symbol + page < 950 && body.contains(r"\hfill")).then_some((page, symbol, tail))
}

impl Japanese {
    pub fn mag(&self) -> f64 {
        self.units.mag
    }
    pub fn column_width(&self, length: &str) -> Option<i32> {
        let length = length.trim();
        let v = if let Some(n) = length
            .strip_suffix(r"\linewidth")
            .or_else(|| length.strip_suffix(r"\textwidth"))
        {
            (if n.is_empty() { 1. } else { number(n)? }) * self.measure
        } else {
            self.units.length(length)?
        };
        (1.0..=self.measure)
            .contains(&v)
            .then_some((v * 1000.).round() as i32)
    }
    pub fn front_space(&self, length: &str, size: u8) -> Option<i32> {
        let (scale, quad) = match size {
            9 => (0.9, 1.027771),
            12 => (1.2, 0.9791565),
            14 => (1.44, 0.9791565),
            17 => (1.728, 0.917237),
            20 => (2.074, 0.917237),
            22 => (2.488, 0.917237),
            n => (n as f64 / 10., 1.),
        };
        let u = Units {
            mag: self.units.mag,
            em: self.units.em * scale * quad,
            zw: self.units.zw * scale,
        };
        let v = u.length(length)?;
        (-72.0..=288.)
            .contains(&v)
            .then_some((v * 1000.).round() as i32)
    }
    pub fn space(&self, length: &str) -> Option<i32> {
        let v = self.units.length(length)?;
        (-72.0..=288.)
            .contains(&v)
            .then_some((v * 1000.).round() as i32)
    }
    pub fn read(preamble: &str, body: &str) -> Option<Self> {
        let clean = strip_comments(preamble);
        let s = clean.as_str();
        let decl = s.split_once(r"\documentclass")?.1;
        let (opts, rest) = option(decl).unwrap_or(("", decl));
        let name = group(rest)?.0.trim();
        let lua = name.starts_with("ltjs");
        let bx = name.starts_with("bxjs");
        // The standard article class with xeCJK is also used in this
        // family of papers. It has its own size tables and does not use
        // JS magnification or the 0.92469 Japanese font scale.
        let xe = name == "article"
            && s.split(r"\usepackage")
                .skip(1)
                .filter_map(|t| group(skip_option(t)))
                .any(|(v, _)| v.split(',').any(|x| x.trim() == "xeCJK"));
        let class = match name {
            "article" if xe => Class::Article,
            "jsarticle" | "ltjsarticle" | "bxjsarticle" => Class::Article,
            "jsreport" | "ltjsreport" | "bxjsreport" => Class::Report,
            "jsbook" | "ltjsbook" | "bxjsbook" => Class::Book,
            _ => return None,
        };
        let options = || opts.split(',').map(str::trim);
        let flag = |name| options().any(|o| o == name);
        let columns = options()
            .filter(|o| matches!(*o, "onecolumn" | "twocolumn"))
            .next_back()
            == Some("twocolumn");
        if ["slide", "tate"].into_iter().any(flag) || xe && columns {
            return None;
        }
        let book = class == Class::Book;
        let report = class == Class::Report || (book && flag("report"));
        let book_layout = book && !report;
        let value = |key: &str| {
            options()
                .filter_map(|o| o.split_once('='))
                .filter(|(k, _)| k.trim() == key)
                .map(|(_, v)| v.trim())
                .next_back()
        };
        let lua_engine = lua || (bx && (flag("lualatex") || flag("luatex") || flag("luahbtex")));
        let ratio = options()
            .filter_map(|o| {
                scale(o).or_else(|| {
                    if !bx {
                        return None;
                    }
                    let base = o.strip_prefix("base=")?.strip_suffix("pt")?;
                    Some(number(base).filter(|n| (6.0..=50.).contains(n))? / 10.)
                })
            })
            .next_back()
            .unwrap_or(1.);
        let nomag = flag("nomag")
            || flag("nomag*")
            || matches!(
                value("magstyle"),
                Some("nomag" | "nomag*" | "real" | "xreal")
            );
        let design = if flag("12pt") {
            12
        } else if flag("11pt") {
            11
        } else {
            10
        };
        let mag = if xe || lua_engine || nomag { 1. } else { ratio };
        let em = 10. * ratio * PT;
        let ja = if xe {
            1.
        } else if bx {
            value("scale")
                .and_then(number)
                .filter(|v| (0.6..=1.4).contains(v))
                .unwrap_or(0.924715)
        } else if lua {
            0.924715
        } else {
            JA
        };
        let zw = em * ja;
        let units = Units { mag, em, zw };
        let len = |v| units.length(v);
        let cv = if xe {
            PT * match design {
                11 => 13.6,
                12 => 14.5,
                _ => 12.,
            }
        } else if flag("8pt") || flag("9pt") {
            1.5 * em
        } else {
            1.6 * em
        };
        let stretch = setting(s, r"\renewcommand", r"\baselinestretch")
            .or_else(|| {
                s.split_once(r"\linespread")
                    .and_then(|(_, t)| group(t))
                    .map(|x| x.0)
            })
            .and_then(number)
            .filter(|n| (0.65..=3.).contains(n))
            .unwrap_or(1.);
        let leading = cv * stretch;
        let topskip = if xe {
            f64::from(design) * PT
        } else if bx {
            em
        } else {
            1.38 * zw
        };
        let set = |name, fallback: f64| {
            setting(s, r"\setlength", name)
                .and_then(len)
                .filter(|v| (0.0..=144.).contains(v))
                .unwrap_or(fallback)
        };
        let indent = set(
            r"\parindent",
            if xe {
                PT * match design {
                    11 => 17.,
                    12 => 18.,
                    _ => 15.,
                }
            } else {
                zw
            },
        );
        let parskip = set(r"\parskip", 0.);
        let mut geom = Vec::new();
        for (args, rest) in s
            .split(r"\usepackage")
            .skip(1)
            .map(|s| option(s).unwrap_or(("", s)))
        {
            if group(rest).is_some_and(|x| x.0.split(',').any(|v| v.trim() == "geometry")) {
                geom.extend(geom_options(args));
            }
        }
        for (args, _) in s.split(r"\geometry").skip(1).filter_map(group) {
            geom.extend(geom_options(args));
        }
        let (mut width, mut height) = options().filter_map(paper).next_back().unwrap_or(if xe {
            (612., 792.)
        } else {
            (210. * MM, 297. * MM)
        });
        if flag("landscape") || geom.contains(&"landscape") {
            std::mem::swap(&mut width, &mut height);
        }
        let mut foot = if book_layout {
            0.
        } else {
            (0.03367 * height).max(cv)
        };
        let mut sep = if book_layout {
            6. * ratio * MM + em - topskip
        } else {
            foot - topskip
        };
        let usable = if book_layout {
            width - 36. * ratio * MM
        } else {
            0.76 * width
        };
        let textwidth = if bx {
            value("textwidth")
                .or_else(|| value("line_length"))
                .and_then(len)
                .or_else(|| value("textwidth-limit").and_then(number).map(|n| n * zw))
        } else {
            None
        };
        let quantum = if columns { 2. * zw } else { zw };
        let round = |w: f64| {
            if bx && value("whole-zw-lines") == Some("false") {
                w
            } else {
                ((w + if bx { 0.005 * PT } else { 0. }) / quantum).floor() * quantum
            }
        };
        let full = round(if book_layout {
            usable
        } else {
            textwidth.unwrap_or(usable)
        });
        let mut measure = if book_layout && !columns {
            full.min(textwidth.map_or(40. * zw, round))
        } else {
            full
        };
        let mut depth = ((0.83 * height - em - sep - foot - topskip) / cv).floor() * cv
            + topskip
            + if bx { 0. } else { em * 0.01 };
        let mut left = (width - full) * 0.5;
        let mut top =
            (height - depth - em - sep - foot) * 0.5 + if bx { em } else { 2. * em } + sep;
        if xe {
            foot = 30. * PT;
            sep = 25. * PT;
            measure = (width - 144.).min(
                PT * match design {
                    11 => 360.,
                    12 => 390.,
                    _ => 345.,
                },
            );
            depth = ((height - 252.) / cv).floor() * cv + topskip;
            left = (width - measure) * if flag("twoside") { 0.4 } else { 0.5 };
            let space = height - 144. - 12. * PT - sep - foot - depth;
            top = 72. + (space / (2. * PT)).floor() * PT + 12. * PT + sep;
        }
        if !geom.is_empty() {
            if let Some((mut w, mut h)) = options()
                .chain(geom.iter().copied())
                .filter_map(stock)
                .last()
            {
                if flag("landscape") || geom.contains(&"landscape") {
                    std::mem::swap(&mut w, &mut h);
                }
                let adjust = if flag("truedimen")
                    || geom
                        .iter()
                        .any(|o| matches!(*o, "truedimen" | "truedimen=true"))
                {
                    1.
                } else {
                    mag
                };
                width = w * adjust;
                height = h * adjust;
            }
            let component = |keys: &[&str], second: bool| {
                geom.iter()
                    .rev()
                    .filter_map(|arg| arg.split_once('='))
                    .find(|p| keys.contains(&p.0.trim()))
                    .and_then(|(_, v)| {
                        let value = group(v).map_or(v, |p| p.0).trim();
                        let value = value
                            .split_once(',')
                            .map_or(value, |(a, b)| if second { b } else { a });
                        len(value.trim())
                    })
            };
            let dim = |keys: &[&str]| component(keys, false);
            width = dim(&["paperwidth", "papersize"]).unwrap_or(width);
            height = component(&["paperheight", "papersize"], true).unwrap_or(height);
            let a = dim(&["left", "inner", "lmargin", "hmargin", "margin"]);
            let b = component(&["right", "outer", "rmargin", "hmargin", "margin"], true);
            let c = component(&["top", "tmargin", "vmargin"], false)
                .or_else(|| component(&["margin"], true));
            let d = component(&["bottom", "bmargin", "vmargin", "margin"], true);
            measure = dim(&["textwidth", "width"]).unwrap_or_else(|| match (a, b) {
                (Some(l), Some(r)) => width - l - r,
                _ => width * 0.7,
            });
            left = a.unwrap_or_else(|| b.map_or((width - measure) / 2., |r| width - measure - r));
            foot = dim(&["footskip"]).unwrap_or(foot);
            sep = dim(&["headsep"]).unwrap_or(sep);
            let head = if geom.contains(&"includehead") || geom.contains(&"includeheadfoot") {
                dim(&["headheight"]).unwrap_or(if xe { 12. * PT } else { 2. * em }) + sep
            } else {
                0.
            };
            let feet = if geom.contains(&"includefoot") || geom.contains(&"includeheadfoot") {
                foot
            } else {
                0.
            };
            depth = dim(&["textheight", "height"]).unwrap_or_else(|| match (c, d) {
                (Some(t), Some(b)) => height - t - b - head - feet,
                _ => height * 0.7 - head - feet,
            });
            top = c.unwrap_or_else(|| {
                d.map_or((height - depth - head - feet) * 0.4, |b| {
                    height - depth - b - head - feet
                })
            }) + head;
        }
        measure = set_length(s, r"\textwidth", &units).unwrap_or(measure);
        depth = set_length(s, r"\textheight", &units).unwrap_or(depth);
        if !(100.0..=width).contains(&measure)
            || !(120.0..=height).contains(&depth)
            || !(0.0..=width - measure + 0.001).contains(&left)
            || !(0.0..=height - depth + 0.001).contains(&top)
            || !(0.0..=200.).contains(&foot)
            || !(-32.0..=200.).contains(&sep)
            || indent >= measure
        {
            return None;
        }
        let part = definition(s, r"\parthead").unwrap_or("");
        let rule = definition(s, r"\breakline").unwrap_or("");
        let custom = !part.is_empty();

        let title = if part.contains(r"\LARGE") {
            zw * 1.728
        } else if part.contains(r"\large") {
            zw * 1.2
        } else {
            zw * 1.44
        };
        let rule_only = gap(&units, rule, r"\vspace");
        let before = gap(&units, part, r"\vspace") + rule_only;
        let after = rule
            .split_once(r"\hrule")
            .map_or(0., |(_, v)| gap(&units, v, r"\vspace"));
        let sub = definition(s, r"\sub").unwrap_or("");
        let sub_before = gap(&units, sub, r"\addvspace");
        let sub_after = gap(&units, sub, r"\vspace");
        let initial = &body[..body.floor_char_boundary(body.len().min(8192))];
        let display = |name, default: f64| {
            setting(initial, r"\setlength", name)
                .and_then(len)
                .filter(|v| (0.0..=120.).contains(v))
                .unwrap_or_else(|| set(name, default))
        };
        let above = display(r"\abovedisplayskip", if xe { topskip } else { 1.1 * em });
        let below = display(r"\belowdisplayskip", if xe { topskip } else { 0.9 * em });
        let above_short = display(r"\abovedisplayshortskip", 0.);
        let below_short = display(
            r"\belowdisplayshortskip",
            if xe {
                PT * if design == 10 { 6. } else { 6.5 }
            } else {
                0.9 * em
            },
        );
        let side = if (book && !flag("oneside") && !flag("vartwoside")) || flag("twoside") {
            width - measure - left
        } else {
            left
        };
        let opening = if flag("openleft") {
            2
        } else if flag("openright") || (book && !flag("openany")) {
            1
        } else {
            0
        };
        let cover = flag("titlepage") || (class != Class::Article && !flag("notitlepage"));
        let kind = if book_layout {
            "book"
        } else if report {
            "report"
        } else {
            "article"
        };
        let mut settings=format!("js-v1 class={kind} unit=10 em={em:.6} zw={zw:.6} cv={cv:.6} leading={leading:.6} top_skip={topskip:.6} left={left:.6} even={side:.6} top={top:.6} width={measure:.6} height={depth:.6} indent={indent:.6} parskip={parskip:.6} title={title:.6} rule_before={before:.6} rule_only={rule_only:.6} rule_after={after:.6} sub_before={sub_before:.6} sub_after={sub_after:.6} above={above:.6} below={below:.6} above_short={above_short:.6} below_short={below_short:.6} headsep={sep:.6} footskip={foot:.6} open={opening} cover={cover} custom={custom}");
        if class != Class::Article && super::numbering::by_section(&clean) {
            settings.push_str(" equations=section");
        }
        // TeX points (including mag) per notional ten-point em.
        // Physical point dimensions like \\jot and \\scriptspace remain
        // unscaled when the class uses nomag or real font sizes.
        let design_scale = (1000. * ratio / mag).round() as i32;
        let jot = set(r"\jot", 3. * mag * PT);
        write!(settings, " design_scale={design_scale} jot={jot:.6}").unwrap();
        // The starred nomag and LuaTeX-ja classes scale the 10/7/5
        // designs. The physical lengths in pt are still independent.
        if (lua_engine || flag("nomag*") || matches!(value("magstyle"), Some("xreal" | "nomag*")))
            && design_scale != 1000
        {
            settings.push_str(" optical=1000");
        }
        if columns {
            let gutter = set(r"\columnsep", 2. * zw);
            if measure - gutter < 12. * zw {
                return None;
            }
            let rule = set(r"\columnseprule", 0.).min(gutter);
            write!(
                settings,
                " columns=2 gutter={gutter:.6} columnrule={rule:.6}"
            )
            .unwrap();
        }
        if flag("english") {
            settings.push_str(" english=true");
        }
        if lua_engine || bx && flag("xelatex") || xe {
            settings.push_str(" modern=true");
        }
        if xe {
            write!(settings, " xe={design}").unwrap();
            if s.split_once(r"\setCJKmainfont")
                .and_then(|(_, t)| group(skip_option(t)))
                .is_some_and(|(name, _)| name.trim() == "IPAexMincho")
            {
                settings.push_str(" ipaex=true");
            }
        }
        if bx && flag("xelatex") {
            settings.push_str(" bx_xe=true");
        }
        if s.split_once(r"\def\tagform@").is_some_and(|(_, t)| {
            t.lines()
                .next()
                .is_some_and(|line| line.contains(r"\small\sffamily"))
        }) {
            settings.push_str(" tag=sans");
        }
        furniture(&mut settings, s);
        let foot_keys = s
            .split_once(r"\fancyfoot[L]")
            .and_then(|(_, v)| group(v))
            .map_or_else(Vec::new, |(foot, _)| {
                foot.split(r"\hyperref")
                    .skip(1)
                    .filter_map(option)
                    .take(64)
                    .map(|(key, _)| key.to_owned())
                    .collect()
            });
        let link = theme::color(s, "blueink").unwrap_or([34, 92, 143]);
        let abstract_name = setting(s, r"\renewcommand", r"\abstractname")
            .unwrap_or(if flag("english") {
                "Abstract"
            } else {
                "概要"
            })
            .to_owned();
        let paragraph_mark = setting(s, r"\renewcommand", r"\jsParagraphMark")
            .unwrap_or(if xe { "" } else { "■" })
            .to_owned();
        let proof_name = setting(s, r"\renewcommand", r"\proofname")
            .or_else(|| definition(s, r"\proofname"))
            .and_then(literal)
            .or_else(|| s.contains("amsthm").then(|| "Proof".into()));
        let secnumdepth = setting(s, r"\setcounter", "secnumdepth")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(if class == Class::Article { 3 } else { 2 });
        Some(Self {
            class,
            english: flag("english"),
            xe,
            columns,
            secnumdepth,
            abstract_name,
            paragraph_mark,
            proof_name,
            width,
            height,
            left,
            top,
            measure,
            depth,
            leading,
            indent,
            body: zw,
            title,
            link,
            settings,
            guide: None,
            foot_keys,
            units,
        })
    }
}

fn set_length(s: &str, name: &str, u: &Units) -> Option<f64> {
    setting(s, r"\setlength", name).and_then(|x| u.length(x))
}

impl Japanese {
    /// Keep the public span representation. The old renderer ignores layout
    /// annotations, and still renders the ordinary page, headings and rule.
    pub fn helpers(
        &self,
        out: &mut String,
        markers: &[String],
        map: &serde_json::Value,
        old: &str,
    ) {
        let mut settings = self.settings.clone();
        if !self.foot_keys.is_empty() {
            let mut labels = std::collections::BTreeMap::new();
            for item in map["items"].as_array().into_iter().flatten() {
                let Some((name, _)) = item["original"]
                    .as_str()
                    .and_then(|s| s.split_once(r"\label"))
                    .and_then(|(_, s)| group(s))
                else {
                    continue;
                };
                let (Some(start), Some(end)) = (item["yu_start"].as_u64(), item["yu_end"].as_u64())
                else {
                    continue;
                };
                if let Some((id, _)) = old
                    .get(start as usize..end as usize)
                    .and_then(|s| s.trim().split_once(":texref"))
                    .and_then(|(_, n)| n.split_once(|c: char| !c.is_ascii_digit()))
                {
                    if !id.is_empty() && id.len() <= 10 {
                        labels.insert(name, format!("texref{id}"));
                    }
                }
            }
            let links = self
                .foot_keys
                .iter()
                .map(|key| labels.get(key.as_str()).map(String::as_str).unwrap_or("-"))
                .collect::<Vec<_>>();
            write!(settings, " links={}", links.join(",")).unwrap();
        }
        // PageStyle reads the entire rest of this field as coordinates.
        // Finish resolving footer links before writing the guide.
        if let Some(guide) = &self.guide {
            write!(settings, " guides={guide}").unwrap();
        }
        writeln!(out,r#"my tex_label(tag: str, p: span) = span {{font:p.font,kind:p.kind,content:p.content,target:cite "layout" tag}}
my tex_config(value: rows) =
    my parts = value.items.map: \p ->
        if p.kind == "paper": tex_label "{}" p
        else if p.kind == "paragraph" and p.content == "front" and not (p.target.family == "layout"): tex_label p.target.family p
        else: p
    rows {{items:parts,}}
my tex_role(tag: str, value: rows) =
    my parts = value.items.map: \p ->
        if tag == "center" and p.target.family == "layout": p
        else if p.kind == "paragraph" or (p.kind == "drawing" and (tag == "rule" or tag == "hrule")): tex_label tag p
        else: p
    rows {{items:parts,}}"#, settings).unwrap();
        if markers.iter().any(|m| m.starts_with(r"\tex_hrule(")) {
            out.push_str(super::environments::RULE);
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_align{")) {
            out.push_str(super::alignment::HELPER);
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_start(")) {
            out.push_str(r#"my tex_start(tag: str) = rows {items:[span {font:standard,kind:"statement-end",content:"",target:cite "layout" tag}],}
"#);
        }
        if markers.iter().any(|m| m == r"\tex_qed()") {
            let stroke = self.space("0.4pt").unwrap_or(399);
            writeln!(out,r#"my tex_qed() =
    my tag name = span {{font:standard,kind:"statement-end",content:"",target:cite "layout" ("line " + name)}}
    my gap = span {{font:current(),kind:"glue",content:"1000 * 1 1 0 0 1 keep",target:cite "" ""}}
    my mark = span {{font:current(),kind:"glue",content:"778 0 0 1 0 0 1 keep",target:cite "" ""}}
    phrase {{items:[gap,tag "qed {stroke}",mark,tag "end"],}}"#).unwrap();
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_summary(")) {
            out.push_str(
                r#"my tex_summary(kind: str, d: _ -> [typography] rows) = tex_role kind: fragment d
"#,
            );
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_body(")) {
            out.push_str(r#"my tex_body(n: int, gap: int) = rows {items:[span {font:standard,kind:"statement-end",content:"",target:cite "layout" ("body " + n.show + " " + gap.show)}],}
"#);
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_items(")) {
            out.push_str(super::lists::HELPERS);
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_pair(")) {
            out.push_str(super::minipage::HELPERS);
        }
        let graph = markers.iter().any(|m| m.starts_with(r"\tex_graph("));
        if graph || markers.iter().any(|m| m.starts_with(r"\tex_tabular(")) {
            out.push_str(super::tables::HELPERS);
        }
        if graph {
            out.push_str(super::scene::nodes::HELPERS);
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_index(")) {
            out.push_str(
                r#"my tex_index(page: int, symbol: int, tail: int, d: _ -> [typography] rows) =
    tex_role ("index " + page.show + " " + symbol.show + " " + tail.show): fragment d
"#,
            );
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_group(")) {
            out.push_str(r#"my tex_group(tag: str, d: _ -> [typography] rows) =
    my body = fragment d
    my begin = span {font:standard,kind:"statement-end",content:"",target:cite "layout" ("group " + tag)}
    my finish = span {font:standard,kind:"statement-end",content:"",target:cite "layout" "endgroup"}
    rows {items:[begin] + body.items + [finish],}
"#);
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_front(")) {
            out.push_str(
                r#"my tex_front(tag: str, d: _ -> [typography] rows) = tex_role tag: fragment d
"#,
            );
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_subtitle{")) {
            out.push_str(
                r#"my tex_subtitle(d: _ -> [typography] rows) = tex_role "subtitle": fragment d
"#,
            );
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_claim(")) {
            out.push_str(r#"my tex_claim(n: int, d: _ -> [typography] rows) =
    my body = fragment d
    my parts = body.items.map: \h ->
        if h.kind == "heading": span {font:h.font,kind:"caption",content:h.content + n.show,target:h.target}
        else: h
    tex_role "claim" (rows {items:parts,})
"#);
        }
        if markers
            .iter()
            .any(|m| m == r"\tex_number" || m == r"\tex_paren")
        {
            out.push_str(r#"my tex_reference(kind: str, key: str) = phrase {items:[span {font:current(),kind:"auto-ref",content:key,target:cite kind ""}],}
my tex_number name = tex_reference "tex-number" name
my tex_paren name = tex_reference "tex-paren" name
"#);
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_join_heading{")) {
            // A markup heading provides the level, counter and label. Insert
            // the editable inline runs before its keep-with-next markers.
            out.push_str(r#"my tex_join_heading(d: _ -> [typography] rows) =
    my body = fragment d
    case body.items:
        [p,a,h,w,k,b,q,..rest] ->
            my title = span {font:h.font,kind:h.kind,content:"",target:h.target}
            if h.kind == "division" and q.kind == "paragraph": rows {items:[p,a,title,b] + rest + [w,k],}
            else: body
        _ -> body
"#);
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_division(")) {
            out.push_str(r#"my tex_division(tag: str, d: _ -> [typography] rows) =
    my body = fragment d
    my star = tag == "chapter-star" or tag == "section-star" or tag == "subsection-star" or tag == "subsubsection-star" or tag == "sub-star"
    my parts = body.items.map: \h ->
        if star and h.kind == "division": span {font:h.font,kind:"section",content:h.content,target:h.target}
"#);
            if self.class != Class::Article {
                // The article template uses level one for both the first
                // heading and its counter. A book needs a real chapter,
                // then ordinary section counters below it.
                out.push_str(r#"        else if h.kind == "division" and tag == "chapter": span {font:h.font,kind:h.kind,content:h.content,target:cite "chapter" h.target.name}
        else if h.kind == "division" and tag == "section": span {font:h.font,kind:h.kind,content:h.content,target:cite "section" h.target.name}
        else if h.kind == "division" and tag == "subsection": span {font:h.font,kind:h.kind,content:h.content,target:cite_at "section" h.target.name 2}
        else if h.kind == "division" and tag == "subsubsection": span {font:h.font,kind:h.kind,content:h.content,target:cite_at "section" h.target.name 3}
"#);
            }
            out.push_str(
                r#"        else: h
    tex_role tag (rows {items:parts,})
"#,
            );
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_unlisted(")) {
            out.push_str(
                r#"my tex_unlisted(name: str, d: _ -> [typography] rows) =
    my body = fragment d
    my parts = body.items.map: \h ->
        if h.kind == "division": span {font:h.font,kind:"section",content:h.content,target:h.target}
        else: h
    tex_role ("unit-short " + name) (rows {items:parts,})
"#,
            );
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_marked(")) {
            out.push_str(r#"my tex_marked(name: str, d: _ -> [typography] rows) = tex_role ("unit " + name): fragment d
"#);
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_box{")) {
            out.push_str(
                r#"my tex_box(d: _ -> [typography] rows) = tex_role "box": fragment d
"#,
            );
        }
        if markers.iter().any(|m| m == r"\tex_first{") {
            out.push_str(
                r#"my tex_first(d: _ -> [typography] rows) = tex_role "unit-first": fragment d
"#,
            );
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_quote(")) {
            out.push_str(r#"my tex_quote(n: int, d: _ -> [typography] rows) = tex_role "quote": paragraph(with_size(fragment d,n),para {align:"auto",indent:0,before:6})
"#);
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_space(")) {
            out.push_str(r#"my tex_space(n: int) = rows {items:[span {font:standard,kind:"statement-end",content:"",target:cite "layout" ("gap " + n.show)}],}
"#);
        }
        if markers.iter().any(|m| m.starts_with(r"\tex_thispage(")) {
            out.push_str(r#"my tex_thispage(s: str) = rows {items:[span {font:standard,kind:"statement-end",content:"",target:cite "layout" ("thispage " + s)}],}
"#);
        }
        if markers.iter().any(|m| m == r"\tex_newpage()") {
            out.push_str(r#"my tex_newpage() = rows {items:[span {font:standard,kind:"statement-end",content:"",target:cite "layout" "next"}],}
"#);
        }
    }

    pub fn apply(
        &self,
        old: &str,
        changes: &mut Vec<super::finish::Change>,
        fallback_leading: usize,
    ) {
        let mut replace = |pattern: &str, insert: String| {
            if let Some(start) = old.find(pattern) {
                changes.push(super::finish::Change {
                    start,
                    end: start + pattern.len(),
                    insert,
                });
            }
        };
        let size = self.body.round() as usize;
        let indent = self.indent.round() as usize;
        let leading = fallback_leading.max(size + 2);
        let w = self.measure.ceil().min(self.width.floor()) as usize;
        let h = self.depth.round().min(self.height.floor()) as usize;
        let left = self.left.min(self.width - w as f64);
        let top = self.top.min(self.height - h as f64);
        let right = self.width - w as f64 - left;
        let bottom = self.height - h as f64 - top;
        replace("my tex_grid = a4 {} 42 1",format!("my tex_grid = page_format {{width:{:.5},height:{:.5},inner:{left:.5},outer:{right:.5},top:{top:.5},bottom:{bottom:.5},leading:{leading}.0}}",self.width,self.height));
        replace(
            "area=measure_grid tex_grid",
            format!("area=just ({size},880,{w},{h},true)"),
        );
        replace("stock tex_grid {}", "tex_grid".into());
        replace(
            "write_article manuscript::get()",
            format!(
                r#"write_article: language {{}} "en": \f -> tex_config: paragraph(with_size(f.render manuscript::get(), 10), para {{align:"auto", indent:{indent}, before:0}})"#
            ),
        );
    }
}
