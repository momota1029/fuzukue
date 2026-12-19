//! Resolve the names in a positioned canvas against the open document only.
//! The layout process receives neither a filesystem root nor a network address.
use std::{
    collections::{BTreeSet, HashMap},
    io::Cursor,
    net::SocketAddr,
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{yumark_images::valid_name, MAX_YUMARK_IMAGE_BYTES};
use image::{ImageFormat, ImageReader};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::document_content::DocumentFile;

#[derive(Default)]
pub(super) struct Images {
    pub owner: Option<(SocketAddr, DocumentFile)>,
    decoded: HashMap<String, Pixmap>,
}

pub(super) fn decode(name: &str, bytes: &[u8]) -> Result<Pixmap> {
    ensure!(
        valid_name(name) && bytes.len() <= MAX_YUMARK_IMAGE_BYTES,
        "Yumark · PNG / JPEG ≤ 4 MiB"
    );
    let format = ImageFormat::from_path(name)?;
    ensure!(
        matches!(format, ImageFormat::Jpeg | ImageFormat::Png)
            && image::guess_format(bytes)? == format,
        "Yumark · invalid PNG / JPEG"
    );
    let (w, h) = ImageReader::with_format(Cursor::new(bytes), format).into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && w <= 8192 && h <= 8192 && w * h <= 16_777_216,
        "Yumark · invalid image size"
    );
    let rgba = image::load_from_memory_with_format(bytes, format)?.into_rgba8();
    let mut pixmap = Pixmap::new(w, h).context("Yumark · invalid image dimensions")?;
    for (to, from) in pixmap.pixels_mut().iter_mut().zip(rgba.pixels()) {
        let [r, g, b, a] = from.0;
        *to = tiny_skia::ColorU8::from_rgba(b, g, r, a).premultiply();
    }
    Ok(pixmap)
}

impl Images {
    // Keep at most the current page, including during a provisional drag.
    pub async fn prepare(&mut self, names: BTreeSet<&str>) -> Result<()> {
        self.decoded.retain(|name, _| names.contains(name.as_str()));
        let mut pixels: usize = self.decoded.values().map(|p| p.pixels().len()).sum();
        for name in names {
            if self.decoded.contains_key(name) {
                continue;
            }
            ensure!(valid_name(name), "Yumark · invalid image name");
            let (address, file) = self
                .owner
                .as_ref()
                .context("Yumark · no document for image")?;
            let bytes = super::assets::read(*address, file, name)
                .await
                .with_context(|| name.to_owned())?;
            let image = decode(name, &bytes).with_context(|| name.to_owned())?;
            pixels += image.pixels().len();
            ensure!(
                pixels <= 33_554_432,
                "Yumark · too many image pixels on one page"
            );
            self.decoded.insert(name.to_owned(), image);
        }
        Ok(())
    }

    pub fn paint(
        &self,
        name: &str,
        paper: &mut Pixmap,
        scale: f32,
        [x, y, w, h]: [f32; 4],
    ) -> Result<()> {
        let image = self.decoded.get(name).context("Yumark · missing image")?;
        let (iw, ih) = (image.width() as f32, image.height() as f32);
        let k = (w / iw).min(h / ih);
        let left = x + (w - iw * k) / 2.;
        let top = y + (h - ih * k) / 2.;
        let transform =
            Transform::from_row(k * scale, 0., 0., k * scale, left * scale, top * scale);
        paper.draw_pixmap(
            0,
            0,
            image.as_ref(),
            &PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..Default::default()
            },
            transform,
            None,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn centered_translucent_image_in_bgra() {
        let mut buf = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(20, 10, image::Rgba([200, 20, 0, 128]))
            .write_to(&mut buf, ImageFormat::Png)
            .unwrap();
        let bytes = buf.into_inner();
        assert!(decode("../x.png", &bytes).is_err());
        assert!(decode("x.jpg", &bytes).is_err());
        let mut images = Images::default();
        images
            .decoded
            .insert("図.png".to_owned(), decode("図.png", &bytes).unwrap());
        let mut paper = Pixmap::new(40, 40).unwrap();
        images
            .paint("図.png", &mut paper, 1., [10., 10., 20., 20.])
            .unwrap();
        assert_eq!(paper.pixel(20, 14).unwrap().alpha(), 0);
        let p = paper.pixel(20, 15).unwrap();
        assert_eq!((p.red(), p.green(), p.blue(), p.alpha()), (0, 10, 100, 128));
        assert_eq!(paper.pixel(20, 25).unwrap().alpha(), 0);
    }
}
