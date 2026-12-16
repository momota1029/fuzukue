//! Private, editable 960 × 540 point slides. All interchange is in memory.
use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use anyhow::{ensure, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod assets;
mod beamer;
mod edit;
#[cfg(test)]
mod tests;
mod write;

pub use beamer::{from_beamer, from_beamer_with_resolver};
pub use edit::{Alignment, Editor};
pub use write::{to_beamer, to_beamer_with_assets, BeamerBundle};

pub const WIDTH: f64 = 960.;
pub const HEIGHT: f64 = 540.;
pub const MAX_JSON: usize = 32 * 1024 * 1024;
pub const MAX_SLIDES: usize = 512;
pub const MAX_ITEMS: usize = 10_000;
pub const MAX_IMAGE: usize = 8 * 1024 * 1024;
pub const MAX_TEXT: usize = 256 * 1024;
pub type Extra = BTreeMap<String, Value>;

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Deck {
    pub version: u32,
    pub title: String,
    pub slides: Vec<Slide>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Slide {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default = "white")]
    pub background: String,
    pub items: Vec<Item>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Item {
    pub id: String,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub text: String,
    #[serde(default = "font_size")]
    pub font_size: f64,
    #[serde(default = "black")]
    pub color: String,
    #[serde(default = "none")]
    pub fill: String,
    #[serde(default)]
    pub bold: bool,
    #[serde(default = "left")]
    pub align: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub link: String,
    #[serde(default)]
    pub source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub src: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<[f64; 4]>,
    #[serde(default)]
    pub rotate: f64,
    #[serde(flatten)]
    pub extra: Extra,
}

fn white() -> String {
    "#FFFFFF".into()
}
fn black() -> String {
    "#000000".into()
}
fn none() -> String {
    "none".into()
}
fn left() -> String {
    "left".into()
}
fn font_size() -> f64 {
    20.
}

impl Deck {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            version: 1,
            title: title.into(),
            slides: vec![],
            extra: Extra::new(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.version == 1, "expected slides version 1");
        ensure!(
            self.slides.len() <= MAX_SLIDES,
            "more than {MAX_SLIDES} slides"
        );
        string(&self.title, MAX_TEXT)?;
        metadata(&self.extra, &["version", "title", "slides"])?;
        let mut ids = HashSet::new();
        let mut count = 0;
        let mut bytes = 0;
        for slide in &self.slides {
            id(&slide.id)?;
            ensure!(ids.insert(&slide.id), "duplicate slide id");
            string(&slide.title, MAX_TEXT)?;
            string(&slide.notes, MAX_TEXT)?;
            color(&slide.background)?;
            metadata(
                &slide.extra,
                &["id", "title", "notes", "background", "items"],
            )?;
            count += slide.items.len();
            ensure!(
                count <= MAX_ITEMS && slide.items.len() <= 1024,
                "too many items (1024 per slide, {MAX_ITEMS} total)"
            );
            let mut item_ids = HashSet::new();
            for item in &slide.items {
                ensure!(item_ids.insert(&item.id), "duplicate item id on slide");
                bytes += item.src.len();
                ensure!(bytes <= MAX_JSON, "embedded images exceed deck budget");
                item.validate()?;
            }
        }
        Ok(())
    }
}

impl Slide {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            notes: String::new(),
            background: white(),
            items: vec![],
            extra: Extra::new(),
        }
    }
}

impl Item {
    pub fn new(id: impl Into<String>, kind: impl Into<String>, [x, y, w, h]: [f64; 4]) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
            x,
            y,
            w,
            h,
            text: String::new(),
            font_size: font_size(),
            color: black(),
            fill: none(),
            bold: false,
            align: left(),
            group: String::new(),
            link: String::new(),
            source: String::new(),
            src: String::new(),
            crop: None,
            rotate: 0.,
            extra: Extra::new(),
        }
    }
    fn validate(&self) -> Result<()> {
        id(&self.id)?;
        ensure!(
            matches!(
                self.kind.as_str(),
                "text" | "image" | "rect" | "arrow" | "note" | "math" | "raw" | "highlight"
            ),
            "unsupported slide item kind"
        );
        ensure!(
            self.x.abs() <= 4096.
                && self.y.abs() <= 4096.
                && (0.01..=4096.).contains(&self.w)
                && (0.01..=4096.).contains(&self.h),
            "invalid item geometry"
        );
        ensure!(
            (1.0..=512.).contains(&self.font_size) && self.rotate.abs() <= 36000.,
            "invalid font size or rotation"
        );
        color(&self.color)?;
        if self.fill != "none" {
            color(&self.fill)?;
        }
        ensure!(
            matches!(self.align.as_str(), "left" | "center" | "right"),
            "invalid text alignment"
        );
        string(&self.text, MAX_TEXT)?;
        string(&self.source, MAX_TEXT)?;
        if !self.group.is_empty() {
            id(&self.group)?;
        }
        ensure!(
            self.link.is_empty() || valid_link(&self.link),
            "invalid HTTP(S) link"
        );
        ensure!(
            self.kind == "image" || (self.src.is_empty() && self.crop.is_none()),
            "only images have src/crop"
        );
        if let Some([l, t, r, b]) = self.crop {
            ensure!(
                [l, t, r, b].iter().all(|v| (0.0..1.0).contains(v)) && l + r < 1. && t + b < 1.,
                "invalid crop fractions"
            );
        }
        if !self.src.is_empty() {
            assets::decode(&self.src)?;
        }
        metadata(
            &self.extra,
            &[
                "id",
                "kind",
                "x",
                "y",
                "w",
                "h",
                "text",
                "font_size",
                "color",
                "fill",
                "bold",
                "align",
                "group",
                "link",
                "source",
                "src",
                "crop",
                "rotate",
            ],
        )
    }
}

fn string(s: &str, limit: usize) -> Result<()> {
    ensure!(
        s.len() <= limit
            && !s
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r')),
        "invalid control character or string over {limit} bytes"
    );
    Ok(())
}
fn id(s: &str) -> Result<()> {
    ensure!(
        !s.trim().is_empty() && s.len() <= 256 && !s.contains(char::is_control),
        "invalid id (1–256 bytes)"
    );
    Ok(())
}
fn color(s: &str) -> Result<()> {
    ensure!(
        s.len() == 7 && s.starts_with('#') && s.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit),
        "expected #RRGGBB"
    );
    Ok(())
}
fn metadata(fields: &Extra, reserved: &[&str]) -> Result<()> {
    ensure!(
        !reserved.iter().any(|k| fields.contains_key(*k)),
        "metadata shadows a built-in field"
    );
    Ok(())
}
fn valid_link(s: &str) -> bool {
    static URL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^(?i:https?)://[\p{L}\p{N}_.-]+(:[0-9]+)?([/?#][^\s\\<>"{}]*)?$"#).unwrap()
    });
    s.len() <= 8192 && !s.contains(char::is_control) && URL.is_match(s)
}

// Limit structural allocation before serde expands untrusted arrays and metadata.
fn budget(input: &str) -> Result<()> {
    ensure!(
        input.len() <= MAX_JSON,
        "slides JSON exceeds {MAX_JSON} bytes"
    );
    let (mut quoted, mut escape, mut depth, mut objects, mut tokens) = (false, false, 0i32, 0, 0);
    for b in input.bytes() {
        if escape {
            escape = false;
            continue;
        }
        match b {
            b'\\' if quoted => escape = true,
            b'"' => quoted = !quoted,
            _ if quoted => (),
            b'{' | b'[' => {
                depth += 1;
                objects += 1;
                ensure!(
                    depth <= 32 && objects <= 50000,
                    "JSON exceeds depth 32 or 50000 containers"
                );
            }
            b'}' | b']' => depth -= 1,
            b',' | b':' => {
                tokens += 1;
                ensure!(tokens <= 600000, "too many JSON fields");
            }
            _ => (),
        }
    }
    Ok(())
}

pub fn parse(input: &str) -> Result<Deck> {
    budget(input)?;
    let deck: Deck = serde_json::from_str(input).context("invalid slides JSON")?;
    deck.validate()?;
    Ok(deck)
}

pub fn to_json(deck: &Deck) -> Result<String> {
    deck.validate()?;
    let json = serde_json::to_string(deck)?;
    budget(&json)?;
    Ok(json)
}

/// Convert one private, fenced study v1 manuscript without opening its sources.
pub fn from_study(input: &str) -> Result<Deck> {
    ensure!(input.len() <= 1024 * 1024, "study exceeds 1 MiB");
    crate::study::slides::convert(input)
}
