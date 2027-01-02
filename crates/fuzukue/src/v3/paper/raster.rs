//! Only bytes supplied by the window's worker are available. A new screen may
//! reference the same filename with different contents, even on a map patch.
use anyhow::{ensure, Context as _, Result};
use fuzukue_v3::yumark_images::{matches_image, pdf_figure};
use image::{ImageFormat, ImageReader};
use std::{
    collections::{BTreeSet, HashMap},
    io::Cursor,
};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

#[derive(Default)]
pub(super) struct Images {
    data: HashMap<String, Vec<u8>>,
    decoded: HashMap<String, Pixmap>,
}

impl Images {
    pub fn update(&mut self, images: &HashMap<String, Vec<u8>>) {
        self.data.retain(|name, old| images.get(name) == Some(old));
        self.decoded.retain(|name, _| self.data.contains_key(name));
        for (name, bytes) in images {
            // The server renders PDF pages for the screen. The original
            // page is passed only to the export process.
            let preview = if pdf_figure(name) {
                "preview.png"
            } else {
                name.as_str()
            };
            if !self.data.contains_key(name) && matches_image(preview, bytes) {
                self.data.insert(name.clone(), bytes.clone());
            }
        }
    }

    pub async fn prepare(&mut self, names: BTreeSet<&str>) -> Result<()> {
        self.decoded.retain(|name, _| names.contains(name.as_str()));
        let mut pixels: usize = self.decoded.values().map(|p| p.pixels().len()).sum();
        for name in names {
            if self.decoded.contains_key(name) {
                continue;
            }
            let bytes = self
                .data
                .get(name)
                .with_context(|| format!("Missing or invalid image {name}"))?;
            let format = if pdf_figure(name) {
                ImageFormat::Png
            } else {
                ImageFormat::from_path(name)?
            };
            ensure!(
                matches!(format, ImageFormat::Png | ImageFormat::Jpeg),
                "Unsupported image"
            );
            let (w, h) = ImageReader::with_format(Cursor::new(bytes), format).into_dimensions()?;
            ensure!(
                w > 0 && h > 0 && w <= 8192 && h <= 8192 && w * h <= 16_777_216,
                "Invalid image size"
            );
            pixels += (w * h) as usize;
            ensure!(pixels <= 33_554_432, "Too many image pixels on one page");
            let rgba = image::load_from_memory_with_format(bytes, format)?.into_rgba8();
            let mut pixmap = Pixmap::new(w, h).context("Invalid image dimensions")?;
            for (to, from) in pixmap.pixels_mut().iter_mut().zip(rgba.pixels()) {
                let [r, g, b, a] = from.0;
                *to = tiny_skia::ColorU8::from_rgba(b, g, r, a).premultiply();
            }
            self.decoded.insert(name.to_owned(), pixmap);
        }
        Ok(())
    }

    pub fn paint(
        &self,
        name: &str,
        paper: &mut Pixmap,
        scale: f32,
        [x, y, w, h]: [f32; 4],
        viewport: Option<([f32; 4], bool)>,
        extra: Transform,
    ) -> Result<()> {
        let image = self.decoded.get(name).context("Missing decoded image")?;
        let (iw, ih) = (image.width() as f32, image.height() as f32);
        ensure!(
            [x, y, w, h].iter().all(|v| v.is_finite()) && w > 0. && h > 0.,
            "Invalid image rectangle"
        );
        let mut clip = None;
        let (sx, sy, left, top) = if let Some(([l, t, r, b], false)) = viewport {
            ensure!(
                [l, t, r, b].iter().all(|v| (0.0..1.0).contains(v)) && l + r < 1. && t + b < 1.,
                "Invalid image crop"
            );
            if l + t + r + b > 0. {
                let mut mask = tiny_skia::Mask::new(paper.width(), paper.height())
                    .context("Invalid mask size")?;
                let rect = tiny_skia::Rect::from_xywh(x * scale, y * scale, w * scale, h * scale)
                    .context("Invalid image mask")?;
                mask.fill_path(
                    &tiny_skia::PathBuilder::from_rect(rect),
                    tiny_skia::FillRule::Winding,
                    true,
                    extra,
                );
                clip = Some(mask);
            }
            let sx = w / (iw * (1. - l - r));
            let sy = h / (ih * (1. - t - b));
            (sx, sy, x - l * iw * sx, y - t * ih * sy)
        } else {
            let k = (w / iw).min(h / ih);
            let baseline = if viewport.is_some() { 1. } else { 0.5 };
            (k, k, x + (w - iw * k) * 0.5, y + (h - ih * k) * baseline)
        };
        let transform =
            Transform::from_row(sx * scale, 0., 0., sy * scale, left * scale, top * scale);
        paper.draw_pixmap(
            0,
            0,
            image.as_ref(),
            &PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..Default::default()
            },
            transform.post_concat(extra),
            clip.as_ref(),
        );
        Ok(())
    }
}
