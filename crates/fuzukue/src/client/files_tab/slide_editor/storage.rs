//! Host paths never enter this module. File I/O requires a native picker path.
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{anyhow, bail, ensure, Context as _, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_reading::{
    deck::{self, Deck, Item, Slide, HEIGHT, WIDTH},
    deck_export,
};
use gpui_kit::RenderImage;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    Json,
    Pdf,
    Pptx,
    Beamer,
}

impl Format {
    pub fn suggestion(self) -> &'static str {
        match self {
            Self::Json => "private.slides.json",
            Self::Pptx => "private.pptx",
            Self::Pdf => "private.pdf",
            Self::Beamer => "private.beamer",
        }
    }
}

#[derive(Clone)]
pub(super) struct Saved {
    pub path: PathBuf,
    revision: [u8; 32],
}

fn check_path(path: &Path) -> Result<&str> {
    use std::path::Component;
    ensure!(
        path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir)),
        "Expected an absolute local path"
    );
    #[cfg(windows)]
    ensure!(
        matches!(path.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))),
        "Expected a local drive"
    );
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("Missing UTF-8 filename")?;
    ensure!(
        !name.contains([':', '\\']) && !name.contains(char::is_control),
        "Invalid filename"
    );
    Ok(name)
}

fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    check_path(path)?;
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= limit as u64,
        "Expected a regular file up to {limit} bytes"
    );
    let file = File::open(path)?;
    ensure!(file.metadata()?.is_file(), "Expected a regular file");
    let mut bytes = vec![];
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "File exceeds {limit} bytes");
    Ok(bytes)
}

pub(super) fn input(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [".slides.json", ".tex", ".study.md", ".pdf"]
        .iter()
        .any(|s| name.ends_with(s))
}

pub(super) fn local(path: PathBuf) -> Result<(Deck, Option<Saved>)> {
    let name = check_path(&path)?.to_ascii_lowercase();
    ensure!(
        input(&name),
        "Expected .slides.json, .tex, .study.md or .pdf"
    );
    let limit = if name.ends_with(".tex") {
        64 * 1024 * 1024
    } else if name.ends_with(".study.md") {
        1024 * 1024
    } else {
        deck::MAX_JSON
    };
    let bytes = read(&path, limit)?;
    let saved = name.ends_with(".slides.json").then(|| Saved {
        path,
        revision: Sha256::digest(&bytes).into(),
    });
    Ok((import(&name, bytes)?, saved))
}

pub(super) fn import(name: &str, bytes: Vec<u8>) -> Result<Deck> {
    let name = name.to_ascii_lowercase();
    if name.ends_with(".pdf") {
        return std::panic::catch_unwind(|| pdf(bytes))
            .map_err(|_| anyhow!("PDF renderer stopped"))?;
    }
    let source = std::str::from_utf8(&bytes)?;
    if name.ends_with(".slides.json") {
        return deck::parse(source);
    }
    let mut deck = if name.ends_with(".tex") {
        deck::from_beamer(source)?
    } else if name.ends_with(".study.md") {
        deck::from_study(source)?
    } else {
        bail!("Unsupported source")
    };
    deck.extra
        .entry("private".to_string())
        .or_insert(true.into());
    Ok(deck)
}

fn fit(w: f64, h: f64, width: f64, height: f64) -> [f64; 4] {
    let factor = (width / w).min(height / h);
    let (w, h) = (w * factor, h * factor);
    [(WIDTH - w) / 2., (HEIGHT - h) / 2., w, h]
}

fn pdf(bytes: Vec<u8>) -> Result<Deck> {
    ensure!(bytes.len() <= deck::MAX_JSON, "PDF exceeds 32 MiB");
    let doc = gpui_pdf::parse(Arc::new(bytes)).map_err(|e| anyhow!("PDF: {e:?}"))?;
    let pages = gpui_pdf::page_dims(&doc);
    ensure!(
        (1..=24).contains(&pages.len()),
        "Choose a PDF with 1–24 pages"
    );
    let mut out = Deck::new("PDF");
    out.extra.insert("private".into(), true.into());
    let mut total = 0;
    for (index, (w, h)) in pages.into_iter().enumerate() {
        ensure!(
            (1.0..=100000.).contains(&w) && (1.0..=100000.).contains(&h),
            "Invalid PDF dimensions"
        );
        let page = gpui_pdf::render_page(&doc, index, (1600. / w.max(h)).min(3.))
            .map_err(anyhow::Error::msg)?;
        let size = page.size(0);
        let (pw, ph) = (u32::from(size.width), u32::from(size.height));
        ensure!(pw.max(ph) <= 1601, "Page exceeds pixel budget");
        let mut rgb = Vec::with_capacity((pw * ph * 3) as usize);
        for p in page
            .as_bytes(0)
            .context("Missing PDF pixels")?
            .chunks_exact(4)
        {
            rgb.extend_from_slice(&[p[2], p[1], p[0]]);
        }
        let mut jpeg = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92).encode(
            &rgb,
            pw,
            ph,
            image::ExtendedColorType::Rgb8,
        )?;
        let mut item = Item::new("page", "image", fit(w.into(), h.into(), WIDTH, HEIGHT));
        item.src = format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg));
        total += item.src.len();
        ensure!(total <= deck::MAX_JSON, "Raster pages exceed 32 MiB");
        item.source = format!("PDF · p. {}", index + 1);
        item.extra.insert("pdf_background".into(), true.into());
        let mut slide = Slide::new(format!("p{}", index + 1), &item.source);
        slide.items.push(item);
        out.slides.push(slide);
    }
    deck::to_json(&out)?;
    Ok(out)
}

pub(super) fn picture(path: &Path) -> Result<Item> {
    let bytes = read(path, deck::MAX_IMAGE)?;
    let mime = match image::guess_format(&bytes)? {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpeg",
        _ => bail!("Expected PNG or JPEG"),
    };
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()?
        .into_dimensions()?;
    let mut item = Item::new(
        super::new_id(),
        "image",
        fit(w.into(), h.into(), 480., 320.),
    );
    item.src = format!("data:image/{mime};base64,{}", STANDARD.encode(bytes));
    let mut test = Deck::new("");
    let mut slide = Slide::new("s", "");
    slide.items.push(item.clone());
    test.slides.push(slide);
    test.validate()?;
    Ok(item)
}

// Only decode data already checked by Deck::validate. Bound total preview
// memory independently from compressed byte limits, including after undo.
pub(super) type Pictures = HashMap<String, Arc<RenderImage>>;
pub(super) fn pictures(deck: &Deck, mut previous: Pictures) -> Result<Pictures> {
    let mut cache = Pictures::new();
    let mut pixels = 0u64;
    for i in deck
        .slides
        .iter()
        .flat_map(|s| &s.items)
        .filter(|i| !i.src.is_empty())
    {
        if cache.contains_key(&i.src) {
            continue;
        }
        let frame = match previous.remove(&i.src) {
            Some(frame) => frame,
            None => preview(&i.src)?,
        };
        let size = frame.size(0);
        pixels += u64::from(u32::from(size.width)) * u64::from(u32::from(size.height));
        ensure!(pixels <= 40_000_000, "Image previews exceed 40 megapixels");
        cache.insert(i.src.clone(), frame);
    }
    Ok(cache)
}

fn preview(src: &str) -> Result<Arc<RenderImage>> {
    let bytes = STANDARD.decode(src.split_once(',').context("Missing image")?.1)?;
    let image = image::load_from_memory(&bytes)?;
    let mut frame = if image.width().max(image.height()) > 1280 {
        image.thumbnail(1280, 1280).to_rgba8()
    } else {
        image.into_rgba8()
    };
    for p in frame.pixels_mut() {
        p.0.swap(0, 2)
    }
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(frame)])))
}

fn write_new(path: &Path, bytes: &[u8], expected: Option<&Saved>) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("Missing folder")?)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    if let Some(old) = expected {
        ensure!(
            old.path == path
                && old.revision == <[u8; 32]>::from(Sha256::digest(read(path, deck::MAX_JSON)?)),
            "File changed on disk. Save a copy."
        );
        temp.persist(path)?;
    } else {
        temp.persist_noclobber(path)?;
    }
    Ok(())
}

pub(super) fn output(
    deck: &Deck,
    format: Format,
    path: &Path,
    expected: Option<&Saved>,
) -> Result<Option<Saved>> {
    let suffix = &format.suggestion()["private".len()..];
    ensure!(
        check_path(path)?.to_ascii_lowercase().ends_with(suffix),
        "Expected {suffix}"
    );
    ensure!(
        expected.is_none() || format == Format::Json,
        "Cannot replace exports"
    );
    ensure!(!deck.slides.is_empty(), "Add a slide first");
    let json = deck::to_json(deck)?;
    match format {
        Format::Json => {
            write_new(path, json.as_bytes(), expected)?;
            return Ok(Some(Saved {
                path: path.into(),
                revision: Sha256::digest(json).into(),
            }));
        }
        Format::Pptx => write_new(path, &deck_export::pptx(&json)?, None)?,
        Format::Pdf => write_new(path, &deck_export::pdf(&json)?, None)?,
        Format::Beamer => {
            let bundle = deck::to_beamer_with_assets(deck)?;
            let mut dir = fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
            dir.create(path)?;
            for (name, data) in bundle.assets {
                ensure!(
                    Path::new(&name).file_name() == Some(name.as_ref()),
                    "Invalid sidecar name"
                );
                write_new(&path.join(name), &data, None)?;
            }
            write_new(&path.join("slides.tex"), bundle.tex.as_bytes(), None)?;
        }
    }
    Ok(None)
}
