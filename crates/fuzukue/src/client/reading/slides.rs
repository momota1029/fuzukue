//! Device-local presentation copies. Only the explicit, flattened selection
//! in Publication crosses the export boundary. No exporter takes a Notebook,
//! a path to an input file, a TeX source, or a serialized project.
mod beamer;
mod pdf;
mod pptx;
#[cfg(test)]
mod tests;

use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use super::{Anchor, Paragraph, Source};

pub(crate) use beamer::is_beamer;

pub const WIDTH: u32 = 960;
pub const HEIGHT: u32 = 540;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    pub fn adjust(&mut self, dx: i32, dy: i32, dw: i32, dh: i32) {
        self.x = self.x.saturating_add_signed(dx).min(WIDTH - self.w);
        self.y = self.y.saturating_add_signed(dy).min(HEIGHT - self.h);
        self.w = self.w.saturating_add_signed(dw).clamp(1, WIDTH - self.x);
        self.h = self.h.saturating_add_signed(dh).clamp(1, HEIGHT - self.y);
    }

    fn valid(&self) -> bool {
        (1..=WIDTH).contains(&self.w)
            && (1..=HEIGHT).contains(&self.h)
            && self.x <= WIDTH - self.w
            && self.y <= HEIGHT - self.h
    }
}

/// Only decoded pixels are copied. Never retain original files, metadata,
/// clipboard paths, alpha-hidden pixels, or the rest of a selected page.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Picture {
    png: Arc<str>,
    width: u32,
    height: u32,
}

impl Picture {
    fn encode(rgb: image::RgbImage) -> Result<Self> {
        let (width, height) = rgb.dimensions();
        let mut out = Cursor::new(Vec::new());
        rgb.write_to(&mut out, image::ImageFormat::Png)?;
        Ok(Self {
            png: STANDARD.encode(out.into_inner()).into(),
            width,
            height,
        })
    }

    pub fn paste(bytes: &[u8]) -> Result<Self> {
        let (w, h) = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()?
            .into_dimensions()?;
        ensure!(w > 0 && h > 0 && w <= 4096 && h <= 4096, "image size");
        let pixels = image::load_from_memory(bytes)?.into_rgba8();
        let mut opaque = image::RgbaImage::from_pixel(w, h, image::Rgba([255; 4]));
        image::imageops::overlay(&mut opaque, &pixels, 0, 0);
        Self::encode(image::DynamicImage::ImageRgba8(opaque).into_rgb8())
    }

    pub fn page(doc: &gpui_pdf::Document, page: usize, crop: Option<[f32; 4]>) -> Result<Self> {
        let index = page.checked_sub(1).context("page")?;
        let (w, h) = *gpui_pdf::page_dims(doc).get(index).context("page")?;
        let rendered =
            gpui_pdf::render_page(doc, index, 1800. / w.max(h)).map_err(anyhow::Error::msg)?;
        let size = rendered.size(0);
        let (w, h) = (size.width.0 as u32, size.height.0 as u32);
        let bgra = rendered.as_bytes(0).context("pixels")?;
        let [x, y, cw, ch] = crop.unwrap_or([0., 0., 1., 1.]);
        let (left, top) = ((x * w as f32).ceil() as u32, (y * h as f32).ceil() as u32);
        let right = (((x + cw) * w as f32).floor() as u32).min(w);
        let bottom = (((y + ch) * h as f32).floor() as u32).min(h);
        ensure!(left < right && top < bottom, "empty crop");
        Self::encode(image::RgbImage::from_fn(
            right - left,
            bottom - top,
            |x, y| {
                let i = (((top + y) * w + left + x) * 4) as usize;
                image::Rgb([bgra[i + 2], bgra[i + 1], bgra[i]])
            },
        ))
    }

    pub fn bytes(&self) -> Result<Vec<u8>> {
        Ok(STANDARD.decode(self.png.as_bytes())?)
    }

    pub fn fit(&self, area: Rect) -> Rect {
        let scale = (area.w as f32 / self.width as f32).min(area.h as f32 / self.height as f32);
        let w = ((scale * self.width as f32).round() as u32).clamp(1, area.w);
        let h = ((scale * self.height as f32).round() as u32).clamp(1, area.h);
        Rect::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Content {
    Text(String),
    Citation(String),
    Box { filled: bool },
    Image(Picture),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Element {
    pub rect: Rect,
    pub content: Content,
}

impl Element {
    pub fn new(content: Content) -> Self {
        let rect = match &content {
            Content::Text(_) => Rect::new(60, 64, 840, 120),
            Content::Citation(_) => Rect::new(32, 480, 896, 52),
            Content::Box { .. } => Rect::new(72, 204, 320, 144),
            Content::Image(pic) => pic.fit(Rect::new(80, 80, 540, 350)),
        };
        Self { rect, content }
    }

    pub fn text(&self) -> Option<&str> {
        match &self.content {
            Content::Text(s) | Content::Citation(s) => Some(s),
            _ => None,
        }
    }

    pub fn size(&self) -> u32 {
        if matches!(self.content, Content::Citation(_)) {
            16
        } else {
            28
        }
    }

    // Common hard wrapping for exports. GPUI and office fonts can still
    // differ, particularly around punctuation and wide glyphs.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for line in self.text().unwrap_or_default().split('\n') {
            let mut width = 0;
            let mut out = String::new();
            for ch in line.chars().filter(|ch| !ch.is_control()) {
                let advance = if ch.is_ascii() {
                    self.size() * 3 / 5
                } else {
                    self.size()
                };
                if width > 0 && width + advance > self.rect.w {
                    lines.push(std::mem::take(&mut out));
                    width = 0;
                }
                out.push(ch);
                width += advance;
            }
            lines.push(out);
        }
        lines
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Field {
    Original,
    Translation,
    Explanation,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Origin {
    Study {
        anchor: Anchor,
        last_page: usize,
        field: Field,
        study_sha256: String,
    },
    Selection {
        anchor: Anchor,
        annotation_id: Option<u64>,
    },
    Page(usize),
    Frame(usize),
    Blank,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Slide {
    pub origin: Origin,
    pub background: Option<Picture>,
    pub items: Vec<Element>,
}

impl Slide {
    pub fn blank() -> Self {
        Self {
            origin: Origin::Blank,
            background: None,
            items: Vec::new(),
        }
    }

    pub fn study(p: &Paragraph, field: Field, study_sha256: &str) -> Result<Self> {
        let value = match field {
            Field::Original => &p.original,
            Field::Translation => &p.translation,
            Field::Explanation => &p.explanation,
        };
        ensure!(!value.trim().is_empty(), "empty selection");
        Ok(Self {
            origin: Origin::Study {
                anchor: p.anchor(),
                last_page: p.last_page,
                field,
                study_sha256: study_sha256.into(),
            },
            items: vec![Element {
                rect: Rect::new(56, 54, 848, 400),
                content: Content::Text(value.clone()),
            }],
            background: None,
        })
    }

    pub fn quote(anchor: Anchor, annotation_id: Option<u64>) -> Result<Self> {
        let Anchor::Quote { ref quote, .. } = anchor else {
            anyhow::bail!("expected quote")
        };
        Ok(Self {
            items: vec![Element::new(Content::Text(quote.clone()))],
            origin: Origin::Selection {
                anchor,
                annotation_id,
            },
            background: None,
        })
    }

    pub fn cite(&mut self, label: String) {
        self.items.push(Element::new(Content::Citation(label)));
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Deck {
    version: u8,
    pub source: Source,
    pub(crate) revision: u64,
    pub slides: Vec<Slide>,
    // Retain unsupported commands verbatim here only. Never execute them.
    pub manuscript: Option<Arc<str>>,
}

impl Deck {
    fn path(profile: &Path, source: &Source) -> Result<PathBuf> {
        let hash = Sha256::digest(serde_json::to_vec(source)?);
        Ok(profile.join("presentations").join(format!("{hash:x}.json")))
    }

    pub fn load(profile: &Path, source: &Source) -> Result<Self> {
        let path = Self::path(profile, source)?;
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    version: 1,
                    source: source.clone(),
                    revision: 0,
                    slides: Vec::new(),
                    manuscript: None,
                })
            }
            Err(e) => return Err(e.into()),
        };
        let deck: Self = serde_json::from_slice(&bytes)?;
        ensure!(
            deck.version == 1 && deck.source == *source && deck.revision != 0,
            "invalid copy"
        );
        ensure!(
            deck.slides
                .iter()
                .flat_map(|s| &s.items)
                .all(|e| e.rect.valid()),
            "invalid geometry"
        );
        Ok(deck)
    }

    /// Commit a working snapshot only after locking and checking the on-disk
    /// generation. This also protects simultaneous edits in the two panes.
    pub fn save(&mut self, profile: &Path) -> Result<()> {
        let path = Self::path(profile, &self.source)?;
        fs::create_dir_all(path.parent().unwrap())?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .read(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        lock.try_lock()?;
        ensure!(
            Self::load(profile, &self.source)?.revision == self.revision,
            "stale copy"
        );
        let mut saved = self.clone();
        saved.revision = rand::random::<u64>().max(1);
        crate::preferences::save(&path, &saved)?;
        self.revision = saved.revision;
        Ok(())
    }

    pub fn restore(&mut self, previous: &Self) {
        self.slides.clone_from(&previous.slides);
        self.manuscript.clone_from(&previous.manuscript);
    }

    pub fn publication(&self, include_pages: bool) -> Publication {
        Publication(
            self.slides
                .iter()
                .map(|s| Page {
                    background: if include_pages {
                        s.background.clone()
                    } else {
                        None
                    },
                    items: s.items.clone(),
                })
                .collect(),
        )
    }
}

pub struct Publication(Vec<Page>);
struct Page {
    background: Option<Picture>,
    items: Vec<Element>,
}

impl Page {
    fn layers(&self) -> impl Iterator<Item = Element> + '_ {
        self.background
            .iter()
            .map(|pic| Element {
                content: Content::Image(pic.clone()),
                rect: pic.fit(Rect::new(0, 0, WIDTH, HEIGHT)),
            })
            .chain(self.items.iter().cloned())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Format {
    Pdf,
    Pptx,
    Beamer,
}

impl Publication {
    pub fn write(&self, format: Format, path: &Path) -> Result<()> {
        ensure!(!self.0.is_empty(), "empty deck");
        // No replace, even if the OS save dialog confirmed overwriting a file.
        // A local file might itself be the reader's original.
        if format == Format::Beamer {
            let (tex, assets) = self.beamer()?;
            fs::create_dir(path)?;
            let write = |name: &str, data: &[u8]| -> Result<()> {
                let mut file = fs::File::create_new(path.join(name))?;
                file.write_all(data)?;
                Ok(())
            };
            for (name, png) in assets {
                write(&name, &png)?;
            }
            return write("slides.tex", tex.as_bytes());
        }
        let bytes = if format == Format::Pdf {
            self.pdf()?
        } else {
            self.pptx()?
        };
        let mut file = tempfile::NamedTempFile::new_in(path.parent().context("directory")?)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist_noclobber(path)?;
        Ok(())
    }
}
