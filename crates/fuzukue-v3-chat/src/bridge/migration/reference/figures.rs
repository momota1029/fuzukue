//! A PDF figure contributes one page, with its original vector content, to
//! the editable manuscript. Extraction, geometry and preview run in the
//! private PDF process. Do not copy a source document's other pages, catalog,
//! forms, or attachments to the new sibling file.
use super::{super::normalize::PdfPage, read::worker};
use anyhow::{bail, ensure, Context as _, Result};
use hayro_interpret::{hayro_syntax::Pdf, InterpreterSettings};
use hayro_write::{ChunkSettings, ExtractionQuery};
use pdf_writer::{Content, Finish, Name, Rect, Ref};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::Write,
    sync::{Mutex, OnceLock},
};

type Sizes = HashMap<[u8; 32], Option<(u32, u32)>>;

pub fn size(bytes: &[u8]) -> Option<(u32, u32)> {
    // Manuscript edits and repagination often request the same dimensions.
    // Hash the actual bytes so a changed figure cannot reuse stale bounds.
    static SIZES: OnceLock<Mutex<Sizes>> = OnceLock::new();
    let sizes = SIZES.get_or_init(Default::default);
    let key: [u8; 32] = Sha256::digest(bytes).into();
    if let Some(value) = sizes.lock().ok()?.get(&key) {
        return *value;
    }
    let size = worker(bytes, Some("size"))
        .ok()
        .and_then(|buf| serde_json::from_slice(&buf).ok());
    let mut cache = sizes.lock().ok()?;
    if cache.len() >= 512 {
        cache.clear();
    }
    cache.insert(key, size);
    size
}

pub fn preview(bytes: &[u8]) -> Result<Vec<u8>> {
    let png = worker(bytes, Some("preview"))?;
    ensure!(
        fuzukue_v3::yumark_images::matches_image("preview.png", &png),
        "Invalid figure preview"
    );
    Ok(png)
}

pub(in super::super) fn page(bytes: &[u8], page: PdfPage) -> Result<Vec<u8>> {
    let mode = format!("page-{}", serde_json::to_string(&page)?);
    let pdf = worker(bytes, Some(&mode))?;
    ensure!(
        pdf.len() <= fuzukue_v3::yumark_images::MAX_PDF_FIGURE_BYTES && pdf.starts_with(b"%PDF-"),
        "Invalid PDF figure"
    );
    Ok(pdf)
}

fn extract(pdf: &Pdf, index: usize, width: f32, height: f32, trim: [i32; 4]) -> Result<Vec<u8>> {
    // The page XObject already applies the original CropBox offset and
    // rotation. graphicx offsets start at the displayed bottom left.
    let [left, bottom, right, top] = trim.map(|v| v as f32 / 1000.);
    let width = width - left - right;
    let height = height - bottom - top;
    ensure!(
        (1.0..=8192.).contains(&width) && (1.0..=8192.).contains(&height),
        "Invalid PDF crop"
    );
    let mut next = Ref::new(1);
    let mut out = pdf_writer::Pdf::new();
    let catalog = next.bump();
    let sheet = next.bump();
    let stream = next.bump();
    let objects = hayro_write::extract(
        pdf,
        Box::new(|| next.bump()),
        ChunkSettings::default(),
        &[ExtractionQuery::new_xobject(index)],
    )
    .map_err(|_| anyhow::anyhow!("Cannot extract PDF page"))?;
    let figure = objects
        .root_refs
        .first()
        .and_then(|r| r.as_ref().ok())
        .context("Cannot extract figure")?;
    let tree = objects.page_tree_parent_ref;
    out.catalog(catalog).pages(tree);
    out.pages(tree).kids([sheet]).count(1);
    let mut page = out.page(sheet);
    let key = Name(b"Fig");
    page.parent(tree)
        .media_box(Rect::new(0., 0., width, height))
        .contents(stream);
    page.resources().x_objects().pair(key, *figure);
    page.finish();
    let mut content = Content::new();
    if trim != [0; 4] {
        content
            .rect(0., 0., width, height)
            .clip_nonzero()
            .end_path();
        content.transform([1., 0., 0., 1., -left, -bottom]);
    }
    content.x_object(key);
    out.stream(stream, &content.finish());
    out.extend(&objects.chunk);
    Ok(out.finish())
}

pub(super) fn serve(pdf: &Pdf, mode: &str, settings: &InterpreterSettings) -> Result<()> {
    let selection = mode
        .strip_prefix("page-")
        .map(serde_json::from_str::<PdfPage>)
        .transpose()?;
    let index = if let Some(spec) = selection {
        ensure!((1..=4096).contains(&spec.number), "Invalid page number");
        spec.number - 1
    } else {
        ensure!(pdf.pages().len() == 1, "Expected a single PDF page");
        0
    };
    let page = pdf.pages().get(index).context("Missing PDF page")?;
    let (w, h) = page.render_dimensions();
    ensure!(
        (1.0..=8192.).contains(&w) && (1.0..=8192.).contains(&h),
        "Invalid PDF figure size"
    );
    let mut stdout = std::io::stdout().lock();
    match mode {
        "size" => {
            let unit = (8192. / w.max(h)).floor().min(16.);
            serde_json::to_writer(
                stdout,
                &((w * unit).round() as u32, (h * unit).round() as u32),
            )?;
        }
        "preview" => {
            let cache = hayro::RenderCache::new();
            // Keep even an uncompressible RGBA preview within the image
            // protocol. The original vector page goes to PDF and LaTeX.
            let scale = 2.0f32.min(2048. / w.max(h)).min((950000. / (w * h)).sqrt());
            let pixmap = hayro::render(
                page,
                &cache,
                settings,
                &Default::default(),
                &hayro::PixmapSettings {
                    x_scale: scale.max(1. / w),
                    y_scale: scale.max(1. / h),
                    ..Default::default()
                },
            );
            stdout.write_all(&pixmap.into_png()?)?;
        }
        _ => {
            let Some(spec) = selection else {
                bail!("Unknown PDF operation")
            };
            // A form extracted by hayro is already clipped to the CropBox.
            // Leave an explicit larger MediaBox pending instead of silently
            // losing content outside that box.
            let media = page.media_box();
            let crop = page.crop_box();
            ensure!(
                !spec.media_box
                    || [media.x0, media.y0, media.x1, media.y1]
                        == [crop.x0, crop.y0, crop.x1, crop.y1],
                "Distinct PDF MediaBox"
            );
            stdout.write_all(&extract(pdf, index, w, h, spec.trim)?)?
        }
    }
    Ok(())
}
