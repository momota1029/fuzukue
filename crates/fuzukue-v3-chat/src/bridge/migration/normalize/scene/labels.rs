//! Keep labels searchable. The drawing font has no subscript alphabet,
//! so use smaller positioned runs instead of Unicode subscript digits.
use super::super::{arg, command, group, skip_option};
use super::{Point, Scene};
use std::fmt::Write;

struct Run {
    text: String,
    shift: i8,
}
enum Anchor {
    West,
    Center,
    East,
}
pub(super) struct Label {
    anchor: Anchor,
    rows: Vec<Vec<Run>>,
    size: f64,
    pub width: f64,
    pub height: f64,
}
fn width(s: &str) -> f64 {
    s.chars()
        .map(|c| match c {
            ' ' | '.' | ',' | 'i' | 'l' | '!' => 0.3,
            'M' | 'W' => 0.88,
            c if c.is_ascii() => 0.56,
            _ => 1.,
        })
        .sum()
}
fn runs(mut s: &str, shift: i8, depth: u8, out: &mut Vec<Run>) -> Option<()> {
    if depth > 12 {
        return None;
    }
    while !s.is_empty() {
        let mut c = s.chars().next()?;
        let mut word = None;
        if c == '{' {
            let (sub, tail) = group(s)?;
            runs(sub, shift, depth + 1, out)?;
            s = tail;
            continue;
        } else if c == '_' || c == '^' {
            let (sub, tail) = arg(&s[1..])?;
            runs(sub, if c == '_' { 1 } else { -1 }, depth + 1, out)?;
            s = tail;
            continue;
        } else if let Some((cmd, t)) = command(s) {
            s = t;
            match cmd {
                "Large" | "large" | "LARGE" | "big" | "Big" | "bigg" | "Bigg" | "operatorname"
                | "mathcal" | "texttt" | "bf" | "normalsize" | "bigl" | "bigr" | "Bigl"
                | "Bigr" | "textbf" | "mathbf" | "mathrm" | "mathsf" | "textsf" | "text"
                | "small" | "tiny" | "rm" | "bfseries" | "scriptsize" | "footnotesize"
                | "displaystyle" | "left" | "right" | "!" => {
                    s = s.trim_start();
                    continue;
                }
                "tfrac" | "frac" => {
                    let (a, t) = arg(t)?;
                    let (b, t) = arg(t)?;
                    runs(a, shift, depth + 1, out)?;
                    runs("/", shift, depth + 1, out)?;
                    runs(b, shift, depth + 1, out)?;
                    s = t;
                    continue;
                }
                "times" => c = '×',
                "subset" => c = '⊂',
                "ell" => c = 'ℓ',
                "sqrt" => c = '√',
                "alpha" => c = 'α',
                "beta" => c = 'β',
                "Gamma" => c = 'Γ',
                "gamma" => c = 'γ',
                "preceq" => c = '≼',
                "succeq" => c = '≽',
                "coloneqq" => word = Some(":="),
                "log" => word = Some("log"),
                "ln" => word = Some("ln"),
                "nu" => c = 'ν',
                "lambda" => c = 'λ',
                "theta" => c = 'θ',
                "phi" => c = 'φ',
                "epsilon" | "varepsilon" => c = 'ε',
                "partial" => c = '∂',
                "approx" => c = '≈',
                "neq" => c = '≠',
                "mapsto" => word = Some("|→"),
                "ldotp" => c = '.',
                "cdots" => c = '…',
                "_" => c = '_',
                "Box" => c = '□',
                "max" => word = Some("max"),
                "min" => word = Some("min"),
                "eta" => c = 'η',
                "circ" => c = '○',
                "sup" => word = Some("sup"),
                "inf" => word = Some("inf"),
                "rhd" => c = '▷',
                "kappa" => c = 'κ',
                "mu" => c = 'μ',
                "xi" => c = 'ξ',
                "pi" => c = 'π',
                "rho" => c = 'ρ',
                "sigma" => c = 'σ',
                "delta" => c = 'δ',
                "infty" => c = '∞',
                "le" | "leq" => c = '≤',
                "ge" | "geq" => c = '≥',
                "in" => c = '∈',
                "to" | "rightarrow" | "longrightarrow" => c = '→',
                "Rightarrow" => c = '⇒',
                "pm" => c = '±',
                "mid" | "|" => c = '|',
                "cdot" => c = '・',
                "dots" | "ldots" => c = '…',
                " " | "," | "quad" | "qquad" => c = ' ',
                "{" => c = '{',
                "}" => c = '}',
                "conv" => word = Some("conv"),
                "mathbb" => {
                    let (v, t) = arg(t)?;
                    if v != "R" {
                        return None;
                    }
                    word = Some("R");
                    s = t;
                }
                _ => return None,
            }
        } else {
            s = &s[c.len_utf8()..];
            if c == '$' {
                continue;
            }
            if c.is_control()
                || matches!(c, '"' | '%' | '#' | '}' | '\u{e000}' | '\u{e001}')
                || c as u32 > 0xffff
            {
                return None;
            }
        }
        if out.last().is_none_or(|r| r.shift != shift) {
            out.push(Run {
                text: String::new(),
                shift,
            });
        }
        let target = &mut out.last_mut()?.text;
        if let Some(w) = word {
            target.push_str(w)
        } else {
            target.push(c)
        }
    }
    Some(())
}
// Axis tick labels must fit in one unshifted text_at command.
pub(in super::super) fn plain_label(s: &str) -> Option<String> {
    let mut parts = vec![];
    runs(s.trim(), 0, 0, &mut parts)?;
    let [part] = parts.as_slice() else {
        return None;
    };
    (part.shift == 0 && !part.text.contains(['≼', '≽']) && width(&part.text) <= 18.)
        .then(|| part.text.clone())
}

// Expand a single layer of simple, one-argument label definitions.
// The result still has to pass the restricted run parser.
fn expand_label(mut s: &str, preamble: &str) -> Option<String> {
    let mut out = String::new();
    while !s.is_empty() {
        if let Some((cmd, tail)) = command(s) {
            let key = format!("\\newcommand{{\\{cmd}}}");
            if let Some(super::super::Declaration {
                count: 0,
                default: None,
                body,
                ..
            }) = preamble
                .find(&key)
                .and_then(|i| super::super::declaration(&preamble[i..]))
            {
                if body.len() <= 80 && !body.contains('#') {
                    out.push_str(body);
                    s = tail;
                    continue;
                }
            }
            if let Some((a, rest)) = group(tail) {
                if let Some(i) = preamble.find(&key) {
                    if let Some(super::super::Declaration {
                        count: 1,
                        default: None,
                        body,
                        ..
                    }) = super::super::declaration(&preamble[i..])
                    {
                        if body.len() <= 80 && body.matches('#').count() == 1 && body.contains("#1")
                        {
                            out.push_str(&body.replace("#1", a));
                            s = rest;
                            continue;
                        }
                    }
                }
            }
            out.push_str(&s[..s.len() - tail.len()]);
            s = tail;
        } else {
            let c = s.chars().next()?;
            out.push(c);
            s = &s[c.len_utf8()..];
        }
    }
    (out.len() <= 1024).then_some(out)
}
impl Label {
    pub fn parse(
        body: &str,
        opts: &str,
        preamble: &str,
        node_font: Option<f64>,
        column: Option<super::Column>,
    ) -> Option<Self> {
        if body.len() > 512 {
            return None;
        }
        let expanded = expand_label(body, preamble)?.replace(['\n', '\r', '\t'], " ");
        let body = expanded.as_str();
        let size = if let Some(column) = column {
            // A font declaration in the node overrides the tikz options.
            let face = command(body.trim_start())
                .map(|v| v.0)
                .filter(|v| super::super::font(v).is_some())
                .or_else(|| {
                    super::super::slide_spacing::SIZE_NAMES
                        .into_iter()
                        .find(|n| opts.contains(&format!("\\{n}")))
                });
            let em = face
                .and_then(|name| super::super::slide_spacing::design(column.class, name))
                .map_or(column.em, |n| match n {
                    11 => 10.95,
                    14 => 14.4,
                    17 => 17.28,
                    21 => 20.74,
                    25 => 24.88,
                    _ => f64::from(n),
                });
            let ja = if body.chars().any(|c| matches!(c, '\u{3000}'..='\u{9fff}')) {
                column.ja_scale
            } else {
                1.
            };
            em * ja * 2.54 / 72.27
        } else if opts.contains("tiny") {
            0.215
        } else if opts.contains("scriptsize") {
            0.25
        } else {
            node_font.unwrap_or(0.285)
        };
        let mut rows = Vec::new();
        let mut w = 0f64;
        for line in body.split(r"\\") {
            let mut row = Vec::new();
            runs(skip_option(line.trim()).trim(), 0, 0, &mut row)?;
            let length = row
                .iter()
                .map(|r| width(&r.text) * if r.shift == 0 { size } else { size * 0.72 })
                .sum::<f64>();
            w = w.max(length);
            rows.push(row);
        }
        let height = size * 1.26 * rows.len() as f64;
        let positioned = |side| super::has(opts, side) || super::value(opts, side).is_some();
        let anchor = if positioned("right") || super::has(opts, "anchor=west") {
            Anchor::West
        } else if positioned("left") || super::has(opts, "anchor=east") {
            Anchor::East
        } else {
            Anchor::Center
        };
        Some(Self {
            anchor,
            rows,
            width: w,
            height,
            size,
        })
    }
    pub fn emit(&self, scene: &Scene, p: Point, ink: &str, code: &mut String) {
        for (n, row) in self.rows.iter().enumerate() {
            let size = |r: &Run| self.size * if r.shift == 0 { 1. } else { 0.72 };
            let mut x = p.0 - row.iter().map(|r| width(&r.text) * size(r)).sum::<f64>() / 2.;
            for r in row {
                let y = p.1 + self.height / 2.
                    - self.size * (1.26 * n as f64 + 0.63 + 0.31 * f64::from(r.shift));
                // The Japanese drawing font lacks the two order relations.
                // Use scalable strokes inside the label's own bounding box.
                for part in r.text.split_inclusive(['≼', '≽']) {
                    let text = part.trim_end_matches(['≼', '≽']);
                    let u = size(r);
                    if !text.is_empty() {
                        // Keep a TikZ pin stable when the line is edited.
                        // Composite labels still need explicit pen positions.
                        let (align, at) = match self.anchor {
                            _ if row.len() != 1 || text != r.text => ("align=\"start\",", x),
                            Anchor::West => ("align=\"start\",", x),
                            Anchor::Center => ("", p.0),
                            Anchor::East => ("align=\"end\",", x + width(text) * u),
                        };
                        let at = scene.pt((at, y));
                        let _ = writeln!(
                            code,
                            "    text_at({align}size={:.0},ink={ink},{at},\"{text}\")",
                            u * scene.scale
                        );
                        x += width(text) * u;
                    }
                    if text.len() != part.len() {
                        let at = |dx: f64, dy: f64| {
                            scene.pt((
                                x + u * if part.ends_with('≼') { dx } else { 1. - dx },
                                y + u * dy,
                            ))
                        };
                        let w = (u * scene.scale * 0.055).max(8.);
                        let _ = writeln!(
                            code,
                            "    paint(pen(width={w:.0},{ink}),polyline([{},{},{},{},{}]))",
                            at(0.88, 0.36),
                            at(0.54, 0.29),
                            at(0.14, 0.08),
                            at(0.54, -0.12),
                            at(0.88, -0.19)
                        );
                        let _ = writeln!(
                            code,
                            "    paint(pen(width={w:.0},{ink}),line({},{}))",
                            at(0.14, -0.16),
                            at(0.88, -0.4)
                        );
                        x += u;
                    }
                }
            }
        }
    }
}
