//! Interpret a PDF in a short-lived process. No paths from the PDF, images,
//! embedded programs or PDF strings become part of the migrated document.
use anyhow::{bail, ensure, Context as _, Result};
use hayro_interpret::{
    font::GlyphRun,
    hayro_cmap::BfString,
    hayro_syntax::{page::Rotation, Pdf},
    interpret_page,
    kurbo::{Affine, BezPath, Rect, Shape},
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, Paint, RenderContent, SoftMask,
};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Seek, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Page {
    pub w: i64,
    pub h: i64,
    pub chars: Vec<(char, i64, i64, i64)>,
    pub rules: Vec<[i64; 4]>,
    pub panels: Vec<([u8; 3], [i64; 4])>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Document {
    pub pages: Vec<Page>,
    pub day: Option<String>,
}

fn pt(v: f64) -> i64 {
    (v * 1000.).round() as i64
}
const MAX_CHARS: usize = 75_000;
const MAX_LINES: usize = 16000;
impl Device<'_> for Page {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'_>, mode: &DrawMode) {
        if self.rules.len() + self.panels.len() >= MAX_LINES || path.elements().len() > 10 {
            return;
        }
        let rect = props.transform.transform_rect_bbox(path.bounding_box());
        let [x, y, w, h] = [rect.x0, rect.y0, rect.width(), rect.height()].map(pt);
        if w < 2000
            || x < 0
            || y < 0
            || x > self.w
            || y > self.h
            || w > self.w + 2000
            || h > self.h + 2000
        {
            return;
        }
        let (top, thick) = match mode {
            DrawMode::Stroke(s) => {
                let weight =
                    pt(f64::from(s.line_width) * props.transform.determinant().abs().sqrt());
                (y - weight / 2, weight)
            }
            DrawMode::Fill(_) | DrawMode::FillAndStroke(..) => {
                if h > 4000 && w < self.w - 2000 {
                    if let Paint::Color(c) = props.paint {
                        let [r, g, b, _] = c.to_rgba().to_rgba8();
                        self.panels.push(([r, g, b], [x, y, w, h]));
                    }
                }
                (y, h)
            }
            DrawMode::Invisible => return,
        };
        if h <= 3000 && (1..=3000).contains(&thick) {
            self.rules.push([x, top, w, thick]);
        }
    }
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, '_>, props: DrawProps<'_>, mode: &DrawMode) {
        if matches!(mode, DrawMode::Invisible) {
            return;
        }
        for g in run.glyphs() {
            if self.chars.len() >= MAX_CHARS {
                return;
            }
            let [a, b, c, d, x, y] = (props.transform * g.transform()).as_coeffs();
            if !(a > 0. && b.abs() < 0.001 * a && c.abs() < 0.001 * d.abs()) {
                continue;
            }
            let (x, y, size) = (pt(x), pt(y), pt(d.abs() * 1000.));
            if x < 0 || x > self.w || y < 0 || y > self.h || !(1..=500000).contains(&size) {
                continue;
            }
            let mut add = |ch: char| {
                let mark = (ch, x, y, size);
                if !ch.is_whitespace() && self.chars.last() != Some(&mark) {
                    self.chars.push(mark);
                }
            };
            match g.as_unicode() {
                Some(BfString::Char(ch)) => add(ch),
                Some(BfString::String(s)) => s.chars().take(8).for_each(add),
                None => {}
            }
        }
    }
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'_>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}
}

const LIMIT: u64 = 64 * 1024 * 1024;
/// Private binary mode. Both input and output belong to the invoking host.
pub fn serve_tex_pdf() -> Result<()> {
    let mut bytes = Vec::new();
    std::io::stdin().take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= LIMIT && bytes.starts_with(b"%PDF-"),
        "Invalid reference"
    );
    let pdf = Pdf::new(bytes).map_err(|_| anyhow::anyhow!("Cannot open reference"))?;
    let mode = std::env::args().nth(2);
    let limit = if mode.is_some() { 4096 } else { 512 };
    ensure!((1..=limit).contains(&pdf.pages().len()), "Too many pages");
    let cache = InterpreterCache::new();
    // Unembedded Ryumin/GothicBBB still carry Adobe-Japan1 character codes.
    // Only consult our own face. Never resolve a font by an input filename.
    let fallback = std::sync::OnceLock::<Option<hayro_interpret::font::FontData>>::new();
    let settings = InterpreterSettings {
        font_resolver: std::sync::Arc::new(move |_| {
            let f = fallback.get_or_init(|| {
                let path = std::path::PathBuf::from(std::env::var_os("YUMARK_FONTS")?)
                    .join("HaranoAjiMincho-Regular.otf");
                Some(std::sync::Arc::new(std::fs::read(path).ok()?))
            });
            Some((f.clone()?, 0))
        }),
        render_content: RenderContent::PAGE,
        ..Default::default()
    };
    if let Some(mode) = mode {
        return super::figures::serve(&pdf, &mode, &settings);
    }
    let mut pages = Vec::new();
    let mut count = 0;
    for page in pdf.pages().iter() {
        ensure!(matches!(page.rotation(), Rotation::None), "Rotated media");
        let (w, h) = page.render_dimensions();
        ensure!(
            (1.0..=5000.).contains(&w) && (1.0..=5000.).contains(&h),
            "Invalid page size"
        );
        let bbox = page.crop_box();
        let flip = Affine::translate((-bbox.x0, bbox.y1)) * Affine::scale_non_uniform(1., -1.);
        let mut context = Context::new(
            flip,
            Rect::new(0., 0., w as f64, h as f64),
            &cache,
            pdf.xref(),
            settings.clone(),
        );
        let mut out = Page {
            w: pt(w as f64),
            h: pt(h as f64),
            ..Default::default()
        };
        interpret_page(page, &mut context, &mut out);
        count += out.chars.len() + out.panels.len() + out.rules.len();
        ensure!(
            out.chars.len() < MAX_CHARS && count < 950000,
            "Reference too large"
        );
        pages.push(out);
    }
    // Restore a printed \today only when the creation date occurs on the cover.
    let day = pdf.metadata().creation_date.as_ref().and_then(|d| {
        let day = chrono::NaiveDate::from_ymd_opt(d.year.into(), d.month.into(), d.day.into())?;
        let front = pages[0]
            .chars
            .iter()
            .take(1024)
            .map(|c| c.0)
            .collect::<String>();
        (front.contains(&day.format("%Y年%-m月%-d日").to_string())
            || front.contains(&day.format("%B%-d,%Y").to_string()))
        .then(|| day.to_string())
    });
    serde_json::to_writer(std::io::stdout().lock(), &Document { pages, day })?;
    Ok(())
}

pub(super) fn read(bytes: &[u8]) -> Result<Document> {
    serde_json::from_slice(&worker(bytes, None)?).context("Invalid PDF measurements")
}

pub(super) fn worker(bytes: &[u8], mode: Option<&str>) -> Result<Vec<u8>> {
    ensure!(
        bytes.starts_with(b"%PDF-") && bytes.len() as u64 <= LIMIT,
        "Invalid PDF"
    );
    let mut input = tempfile::tempfile()?;
    input.write_all(bytes)?;
    input.rewind()?;
    let mut output = tempfile::tempfile()?;
    let mut cmd = Command::new(std::env::current_exe()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut worker = cmd
        .arg("--measure-tex-pdf")
        .args(mode)
        .stdin(input)
        .stdout(output.try_clone()?)
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Ok(Some(status)) = worker.try_wait() {
            ensure!(status.success(), "Unsupported PDF");
            break;
        }
        if start.elapsed() > Duration::from_secs(25)
            || !output.metadata().is_ok_and(|m| m.len() < LIMIT)
        {
            let _ = worker.kill();
            let _ = worker.wait();
            bail!("PDF reader limit");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    output.rewind()?;
    let mut result = Vec::new();
    output.take(LIMIT).read_to_end(&mut result)?;
    Ok(result)
}
