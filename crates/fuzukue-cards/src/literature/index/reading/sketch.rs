//! Bounded, offline illustration of glossary entries. No user markup, paths
//! or external resources are emitted into the drawing.
use super::*;

const INK: &str = "#44505c";
const BLUE: &str = "#1f5f8b";

fn scalar(p: &Value, key: &str, default: f64) -> Result<f64> {
    let Some(v) = p.get(key) else {
        return Ok(default);
    };
    v.as_f64()
        .filter(|n| n.is_finite() && n.abs() <= 16384.)
        .context("invalid sketch dimension")
}

fn point(p: &Value, key: &str, default: [f64; 2]) -> Result<[f64; 2]> {
    let Some(v) = p.get(key) else {
        return Ok(default);
    };
    let coords = v
        .as_sequence()
        .filter(|values| values.len() == 2)
        .context("expected a pair of sketch coordinates")?;
    let f = |i: usize| {
        coords[i]
            .as_f64()
            .filter(|n| n.is_finite() && n.abs() <= 16384.)
            .context("invalid sketch coordinate")
    };
    Ok([f(0)?, f(1)?])
}

fn color<'a>(p: &'a Value, key: &str, default: &'a str) -> Result<&'a str> {
    let Some(value) = p.get(key) else {
        return Ok(default);
    };
    let c = value.as_str().context("invalid sketch color")?;
    ensure!(
        matches!(c, "none" | "white" | "black" | "transparent")
            || c.strip_prefix('#')
                .is_some_and(|hex| matches!(hex.len(), 3 | 4 | 6 | 8)
                    && hex.bytes().all(|b| b.is_ascii_hexdigit())),
        "use a plain hexadecimal color"
    );
    Ok(c)
}

struct Drawing<'a> {
    stencils: &'a Mapping,
    stack: Vec<String>,
    output: String,
    remaining: &'a mut usize,
}

impl Drawing<'_> {
    fn draw(&mut self, source: &Value) -> Result<()> {
        let list = source
            .get("parts")
            .unwrap_or(source)
            .as_sequence()
            .context("expected sketch parts")?;
        for part in list {
            ensure!(
                part.is_mapping() && *self.remaining > 0,
                "invalid or excessive sketch parts"
            );
            *self.remaining -= 1;
            let [x, y] = point(part, "at", [0., 0.])?;
            let label = part
                .get("label")
                .map(|s| s.as_str().context("expected a sketch label"))
                .transpose()?
                .unwrap_or("");
            ensure!(label.len() <= 1024, "sketch label too long");
            if let Some(id) = part.get("stencil") {
                let name = id.as_str().context("invalid stencil name")?;
                ensure!(
                    self.stack.len() < 6 && !self.stack.iter().any(|k| k == name),
                    "cyclic or too deeply nested stencil"
                );
                let stencils = self.stencils;
                let stencil = stencils.get(name).context("unknown stencil")?;
                let scale = scalar(part, "scale", 1.)?;
                ensure!((0.01..=100.).contains(&scale), "invalid stencil scale");
                self.stack.push(name.to_string());
                write!(
                    self.output,
                    r#"<g transform="translate({x} {y}) scale({scale})">"#
                )?;
                self.draw(stencil)?;
                self.stack.pop();
                let [a, b] = point(stencil, "label_at", [0., 0.])?;
                self.label(a, b, label, 11., "middle", INK)?;
                self.output.push_str("</g>");
            } else {
                self.shape(part, x, y, label)?;
            }
            ensure!(self.output.len() <= 1024 * 1024, "sketch too large");
        }
        Ok(())
    }

    fn label(&mut self, x: f64, y: f64, s: &str, size: f64, anchor: &str, ink: &str) -> Result<()> {
        ensure!(
            matches!(anchor, "start" | "middle" | "end") && (1.0..=128.).contains(&size),
            "invalid text alignment or size"
        );
        if !s.is_empty() {
            write!(
                self.output,
                r#"<text x="{x}" y="{y}" text-anchor="{anchor}" fill="{ink}" stroke="none" font-size="{size}">{}</text>"#,
                esc(s)
            )?;
        }
        Ok(())
    }

    fn shape(&mut self, p: &Value, x: f64, y: f64, label: &str) -> Result<()> {
        let kind = p["kind"].as_str().context("missing sketch shape")?;
        let ink = color(
            p,
            "stroke",
            if matches!(kind, "wave" | "dot" | "spiral") {
                BLUE
            } else {
                INK
            },
        )?;
        let fill = color(
            p,
            "fill",
            match kind {
                "rect" => "#eef4f9",
                "dot" => ink,
                _ => "#fdf3e3",
            },
        )?;
        let positive = |key, default| -> Result<f64> {
            let n = scalar(p, key, default)?;
            ensure!(n > 0., "expected a positive sketch dimension");
            Ok(n)
        };
        let (a, b) = match kind {
            "rect" | "round" | "ellipse" => {
                let w = positive("w", 90.)?;
                let h = positive("h", 34.)?;
                if kind == "ellipse" {
                    write!(
                        self.output,
                        r#"<ellipse cx="{x}" cy="{y}" rx="{}" ry="{}" fill="{fill}" stroke="{ink}"/>"#,
                        w / 2.,
                        h / 2.
                    )?;
                } else {
                    write!(
                        self.output,
                        r#"<rect x="{}" y="{}" width="{w}" height="{h}" rx="{}" fill="{fill}" stroke="{ink}"/>"#,
                        x - w / 2.,
                        y - h / 2.,
                        if kind == "round" { h / 2. } else { 5. }
                    )?;
                }
                (x, y + 4.)
            }
            "text" => {
                let anchor = p
                    .get("anchor")
                    .map(|v| v.as_str().context("invalid anchor"))
                    .transpose()?
                    .unwrap_or("middle");
                return self.label(
                    x,
                    y,
                    label,
                    positive("size", 11.)?,
                    anchor,
                    if p["mute"].as_bool() == Some(true) {
                        "#657582"
                    } else {
                        ink
                    },
                );
            }
            "line" | "arrow" => {
                ensure!(p.get("to").is_some(), "missing sketch endpoint");
                let [x2, y2] = point(p, "to", [0., 0.])?;
                let dash = if p["dashed"].as_bool() == Some(true) {
                    r#" stroke-dasharray="5 4""#
                } else {
                    ""
                };
                write!(
                    self.output,
                    r#"<path d="M{x} {y}L{x2} {y2}" stroke="{ink}"{dash}/>"#
                )?;
                if kind == "arrow" {
                    let angle = (y2 - y).atan2(x2 - x).to_degrees();
                    let head = if p["blunt"].as_bool() == Some(true) {
                        "M0 -5V5"
                    } else {
                        "M-7 -4L0 0L-7 4"
                    };
                    write!(
                        self.output,
                        r#"<path d="{head}" stroke="{ink}" transform="translate({x2} {y2}) rotate({angle})"/>"#
                    )?;
                }
                ((x + x2) / 2., y.min(y2) - 5.)
            }
            "dot" => {
                let r = positive("r", 4.)?;
                write!(
                    self.output,
                    r#"<circle cx="{x}" cy="{y}" r="{r}" fill="{fill}"/>"#
                )?;
                (x, y - r - 4.)
            }
            "brace" => {
                let len = positive("len", 120.)?;
                write!(
                    self.output,
                    r#"<path d="M{x} {y}v4h{len}v-4" stroke="{ink}"/>"#
                )?;
                (x + len / 2., y + 16.)
            }
            "wave" | "spiral" => {
                let wave = kind == "wave";
                let len = positive("len", if wave { 200. } else { 120. })?;
                let turns = positive("turns", 3.)?;
                ensure!(turns.fract() == 0. && turns <= 128., "invalid sketch turns");
                let count = if wave {
                    (len / 14.).round().clamp(1., 256.) as usize
                } else {
                    2 * turns as usize
                };
                let radius = if wave {
                    positive("amp", 6.)?
                } else {
                    positive("r", 13.)?
                };
                let step = len / count as f64;
                write!(self.output, r#"<path stroke="{ink}" d="M{x} {y}"#)?;
                for i in 0..count {
                    if wave {
                        let dy = if i % 2 == 0 { radius } else { -radius };
                        write!(self.output, "q{} {dy} {step} 0", step / 2.)?;
                    } else {
                        write!(self.output, "a{radius} {radius} 0 0 {} {step} 0", i % 2)?;
                    }
                }
                self.output.push_str("\"/>");
                (x + len / 2., y - radius - 6.)
            }
            _ => bail!("unknown sketch shape"),
        };
        self.label(a, b, label, 11., "middle", INK)
    }
}

pub(in crate::literature) fn render(
    input: &mut Input<'_>,
    config: &toml::Value,
    args: &[String],
) -> Result<String> {
    let (target, html) = match args {
        [opt] if opt == "--check" => (None, false),
        [id] if valid_summary_id(id) && !id.starts_with('-') => (Some(id), false),
        [id, opt] if opt == "--html" && valid_summary_id(id) => (Some(id), true),
        _ => bail!("expected sketch --check | sketch TERM [--html]"),
    };
    let mut symbols = Mapping::new();
    let mut terms = BTreeMap::new();
    if let Some(shared) = config.get("terms").and_then(|cfg| cfg.get("shared")) {
        let folder = shared
            .as_str()
            .filter(|name| relative(name))
            .context("use a local shared term folder")?;
        ensure!(
            input.children(Path::new(folder))?.is_some(),
            "missing shared term folder"
        );
        symbols = read_mapping(input, &format!("{folder}/stencils.yaml"))?;
        for (id, fields) in markdown_documents(input, folder)? {
            ensure!(terms.insert(id, fields).is_none(), "duplicate shared term");
        }
    }
    for (name, stencil) in read_mapping(input, "pool/stencils.yaml")? {
        symbols.insert(name, stencil);
    }
    let mut local = BTreeSet::new();
    for (id, fields) in markdown_documents(input, "pool/terms")? {
        ensure!(local.insert(id.clone()), "duplicate term");
        terms.insert(id, fields);
    }
    let mut count = 0;
    let mut budget = if target.is_none() { 8192 } else { 1024 };
    if target.is_none() {
        for (key, v) in &symbols {
            ensure!(
                key.as_str().is_some_and(valid_summary_id),
                "invalid stencil name"
            );
            Drawing {
                stencils: &symbols,
                stack: vec![],
                output: String::new(),
                remaining: &mut budget,
            }
            .draw(v)?;
        }
    }
    for (id, fields) in terms {
        if target.is_some_and(|t| *t != id) {
            continue;
        }
        let Some(sk) = fields.get("sketch") else {
            continue;
        };
        ensure!(
            sk.is_mapping() && sk.get("parts").is_some(),
            "sketch needs parts"
        );
        let [w, h] = point(sk, "size", [360., 110.])?;
        ensure!(w >= 1. && h >= 1., "invalid sketch size");
        let title = field(&fields, &["title"])?;
        let title = fallback(&title, &id);
        let mut drawing = Drawing {
            stencils: &symbols,
            stack: vec![],
            output: String::new(),
            remaining: &mut budget,
        };
        drawing.draw(sk).with_context(|| format!("term {id}"))?;
        count += 1;
        if target.is_some() {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" role="img" aria-label="{}" fill="none" stroke-width="1.5" font-family="system-ui,sans-serif">{}</svg>"#,
                esc(title),
                drawing.output
            );
            if !html {
                return Ok(svg);
            }
            let caption = sk.get("caption").and_then(Value::as_str).unwrap_or("");
            return Ok(format!("{}<figure>{svg}<figcaption>{}</figcaption></figure><small>用語の説明図 · 根拠の判定には使用しない</small></body></html>",page(title,"用語の挿図"),esc(caption)));
        }
    }
    ensure!(target.is_none(), "term sketch not found");
    Ok(json!({"sketches":count,"stencils":symbols.len()}).to_string())
}
