//! In-memory export of serialized v1 slide decks. See docs/slide-export.md.
use std::collections::HashSet;

use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;

mod inflate;
mod math;
mod pdf;
mod picture;
mod pptx;
#[cfg(test)]
mod tests;
mod zip;

/// Write an editable, store-only PowerPoint package without external resources.
pub fn pptx(json: &str) -> Result<Vec<u8>> {
    pptx::write(&prepare(json, advance, advance)?)
}

/// Write a landscape PDF using the viewer's Japanese CID font support.
pub fn pdf(json: &str) -> Result<Vec<u8>> {
    pdf::write(&prepare(json, pdf::advance, pdf::math_advance)?)
}

// Private projection only. Unknown metadata is skipped, never interpreted.
#[derive(Deserialize)]
struct Input {
    version: u32,
    #[serde(default)]
    title: String,
    slides: Vec<Slide>,
}

#[derive(Deserialize)]
struct Slide {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    background: String,
    items: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    id: String,
    kind: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    #[serde(default)]
    rotate: f64,
    #[serde(default)]
    text: String,
    #[serde(default = "default_size")]
    font_size: f64,
    #[serde(default)]
    color: String,
    #[serde(default)]
    fill: String,
    #[serde(default)]
    bold: bool,
    #[serde(default)]
    align: String,
    #[serde(default)]
    group: String,
    #[serde(default)]
    link: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    src: String,
    crop: Option<[f64; 4]>,
    #[serde(skip)]
    picture: Option<picture::Picture>,
    #[serde(skip)]
    lines: Vec<String>,
    #[serde(skip)]
    math: Option<Vec<math::Line>>,
}

fn default_size() -> f64 {
    20.0
}

const MAX_LINES: usize = 32_768;

// Keep UTF-16 strings, including a possible BOM, below the PDF 1.7
// implementation limit of 32767 bytes per string.
fn check_string(s: &str) -> Result<()> {
    ensure!(
        s.encode_utf16().count() <= 16_382,
        "string exceeds 16382 UTF-16 units"
    );
    Ok(())
}

fn valid_text(s: &str) -> bool {
    s.chars().all(|c| {
        matches!(c, '\n' | '\r' | '\t') || (c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}'))
    })
}

fn color(s: &mut String, default: &str) -> Result<()> {
    if s.is_empty() {
        *s = default.to_owned();
    }
    ensure!(
        s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit()),
        "expected #RRGGBB"
    );
    Ok(())
}

// Only emit an absolute HTTP(S) URI. No credentials, control characters,
// backslashes or relative paths. Percent-encode non-ASCII paths for OPC/PDF.
fn uri(s: &str) -> Result<String> {
    let (scheme, rest) = s.split_once("://").context("expected an HTTP(S) link")?;
    ensure!(
        scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"),
        "unsafe link scheme"
    );
    ensure!(
        s.len() <= 8192
            && !s
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '\\'),
        "invalid link"
    );
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = if let Some(addr) = authority.strip_prefix('[') {
        let (ip, tail) = addr.split_once(']').context("invalid IPv6 host")?;
        ip.parse::<std::net::Ipv6Addr>()?;
        (ip, tail)
    } else {
        let end = authority.find(':').unwrap_or(authority.len());
        let (host, port) = authority.split_at(end);
        ensure!(
            host.trim_end_matches('.')
                .split('.')
                .all(|label| !label.is_empty()
                    && label
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')),
            "invalid link host (use ASCII or punycode)"
        );
        (host, port)
    };
    ensure!(!host.is_empty(), "missing link host");
    if !port.is_empty() {
        port.strip_prefix(':')
            .context("invalid port")?
            .parse::<u16>()?;
    }
    let mut out = format!("{scheme}://{authority}");
    let path = &rest[authority.len()..];
    for (i, b) in path.bytes().enumerate() {
        if b == b'%' {
            ensure!(
                path.as_bytes()
                    .get(i + 1..i + 3)
                    .is_some_and(|p| p.iter().all(u8::is_ascii_hexdigit)),
                "invalid link escape"
            );
        }
        if b.is_ascii_alphanumeric() || b"-._~:/?#@!$&'()*+,;=%".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(out)
}

fn prepare(json: &str, advance: fn(char) -> f64, math_advance: fn(char) -> f64) -> Result<Input> {
    ensure!(json.len() <= 32 * 1024 * 1024, "deck exceeds 32 MiB");
    let mut input: Input = serde_json::from_str(json).context("invalid slides JSON")?;
    ensure!(input.version == 1, "unsupported slides version");
    ensure!(
        (1..=512).contains(&input.slides.len()),
        "expected 1..512 slides"
    );
    ensure!(valid_text(&input.title), "invalid deck title");
    check_string(&input.title)?;
    let mut ids = HashSet::new();
    let mut items = 0;
    let mut pixels = 0;
    let mut lines = 0;
    let mut bytes = input.title.len();
    for (index, slide) in input.slides.iter_mut().enumerate() {
        ensure!(
            !slide.id.trim().is_empty() && ids.insert(&slide.id),
            "empty or duplicate slide id at slide {}",
            index + 1
        );
        ensure!(
            [&slide.id, &slide.title, &slide.notes]
                .iter()
                .all(|s| valid_text(s)),
            "invalid slide text"
        );
        color(&mut slide.background, "#FFFFFF")?;
        check_string(&slide.title)?;
        check_string(&slide.id)?;
        items += slide.items.len();
        ensure!(items <= 10_000, "deck exceeds 10000 items");
        bytes += slide.title.len() + slide.id.len() + slide.notes.len();
        slide.notes = slide.notes.replace("\r\n", "\n").replace('\r', "\n");
        if !slide.notes.is_empty() {
            lines += slide.notes.split('\n').count();
        }
        ensure!(lines <= MAX_LINES, "deck exceeds 32768 lines");
        let mut seen = HashSet::new();
        for (n, item) in slide.items.iter_mut().enumerate() {
            ensure!(
                !item.id.trim().is_empty() && seen.insert(item.id.clone()),
                "empty or duplicate item id on slide {}",
                index + 1
            );
            item.prepare(&mut pixels)
                .with_context(|| format!("slide {}, item {}", index + 1, n + 1))?;
            bytes += [&item.text, &item.id, &item.link, &item.source, &item.group]
                .iter()
                .map(|s| s.len())
                .sum::<usize>();
            ensure!(bytes <= 1024 * 1024, "deck text exceeds 1 MiB");
            check_string(&item.description())?;
            if item.picture.is_none() {
                if item.kind == "math" {
                    item.math = math::layout(&item.text, item.w, item.font_size, math_advance);
                }
                if let Some(layout) = &item.math {
                    lines += layout.len();
                    ensure!(lines <= MAX_LINES, "deck exceeds 32768 lines");
                } else {
                    item.lines = wrap(
                        &item.text,
                        item.w / item.font_size,
                        MAX_LINES - lines,
                        advance,
                    )?;
                    lines += item.lines.len();
                }
            }
        }
        ensure!(bytes <= 1024 * 1024, "deck text exceeds 1 MiB");
    }
    Ok(input)
}

impl Item {
    fn prepare(&mut self, pixels: &mut u64) -> Result<()> {
        ensure!(
            [&self.id, &self.text, &self.source, &self.group]
                .iter()
                .all(|s| valid_text(s)),
            "invalid XML character"
        );
        ensure!(
            self.x.abs() <= 100_000.
                && self.y.abs() <= 100_000.
                && (0.001..=100_000.).contains(&self.w)
                && (0.001..=100_000.).contains(&self.h)
                && self.rotate.is_finite(),
            "invalid geometry"
        );
        self.rotate %= 360.;
        // DrawingML point spacing tops out at 1584 pt (1.2 times 1320).
        ensure!((1.0..=1320.).contains(&self.font_size), "invalid font size");
        self.font_size = (self.font_size * 100.).round() / 100.;
        ensure!(
            matches!(self.align.as_str(), "" | "left" | "center" | "right"),
            "unsupported alignment"
        );
        if !self.link.is_empty() {
            self.link = uri(&self.link)?;
        }
        if self.kind != "image" {
            ensure!(
                self.src.is_empty() && self.crop.is_none(),
                "src and crop require an image"
            );
        } else if self.src.is_empty() {
            ensure!(self.crop.is_none(), "crop requires embedded pixels");
            self.text = format!("[image unavailable] {}", self.text);
        } else {
            if let Some(crop) = self.crop.as_mut() {
                for fraction in crop.iter_mut() {
                    ensure!((0.0..1.).contains(fraction), "invalid crop");
                    *fraction = (*fraction * 100_000.).round() / 100_000.;
                }
                ensure!(
                    crop[0] + crop[2] <= 0.99999 && crop[1] + crop[3] <= 0.99999,
                    "empty crop"
                );
            }
            self.picture = Some(picture::decode(&self.src, pixels)?);
            self.src = String::new();
        }
        color(&mut self.color, "#000000")?;
        match self.kind.as_str() {
            "note" | "highlight" | "rect" | "arrow" | "image" | "text" | "math" | "raw" => (),
            _ => bail!("unsupported item kind"),
        };
        if self.fill.is_empty() {
            self.fill = "none".to_owned();
        }
        if self.fill != "none" {
            color(&mut self.fill, "none")?;
        }
        Ok(())
    }

    fn outline(&self) -> bool {
        self.fill == "none" && matches!(self.kind.as_str(), "rect" | "arrow" | "highlight" | "note")
    }

    fn description(&self) -> String {
        if self.picture.is_some() && !self.text.is_empty() {
            format!("{}\n{}", self.text, self.source)
        } else {
            self.source.clone()
        }
    }
}

// Estimated non-Helvetica widths in ems.
fn advance(c: char) -> f64 {
    match c {
        '\u{300}'..='\u{36f}' | '\u{3099}' | '\u{309a}' | '\u{fe00}'..='\u{fe0f}' => 0.,
        ' '..='~' | '\u{ff61}'..='\u{ff9f}' => 0.5,
        _ => 1.,
    }
}

fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ")
}

// Both writers use the same explicit breaks and allow overflow at the bottom.
fn wrap(text: &str, width: f64, remaining: usize, advance: fn(char) -> f64) -> Result<Vec<String>> {
    if text.is_empty() {
        return Ok(vec![]);
    }
    ensure!(remaining > 0, "deck exceeds 32768 lines");
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0.;
    for c in normalize_text(text).chars() {
        let next = advance(c);
        if c == '\n' || (used > 0. && next > 0. && used + next > width) {
            ensure!(lines.len() + 1 < remaining, "deck exceeds 32768 lines");
            check_string(&line)?;
            lines.push(std::mem::take(&mut line));
            used = 0.;
        }
        if c != '\n' {
            line.push(c);
            used += next;
        }
    }
    check_string(&line)?;
    lines.push(line);
    Ok(lines)
}

const fn crc_table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut v = i as u32;
        let mut j = 0;
        while j < 8 {
            v = (v >> 1) ^ if v & 1 == 1 { 0xedb88320 } else { 0 };
            j += 1;
        }
        table[i] = v;
        i += 1;
    }
    table
}

fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = crc_table();
    !bytes.iter().fold(!0u32, |crc, &b| {
        (crc >> 8) ^ TABLE[((crc as u8) ^ b) as usize]
    })
}
