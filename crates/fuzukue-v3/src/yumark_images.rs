//! Limits and file checks for images placed on the paper surface.
pub const MAX_YUMARK_IMAGE_BYTES: usize = 4 * 1024 * 1024;
/// A single vector page can contain several compressed plots and their fonts.
/// The preview remains a separate raster image with the smaller limit.
pub const MAX_PDF_FIGURE_BYTES: usize = 8 * 1024 * 1024;
/// A transient layout hint, never a file created next to the manuscript.
pub const MEDIA_INPUT: &str = ".yumark-media";

/// Intrinsic dimensions are used for in-flow figures and the clipping
/// rectangle of placed slide images. They never change the manuscript.
pub fn needs_dimensions(source: &str) -> bool {
    source.contains(r"\graphic(") || source.contains(r"\image_at(")
}

#[derive(Default)]
pub struct Dimensions(std::collections::BTreeMap<String, (u32, u32)>);

impl Dimensions {
    /// Parse headers without expanding the pixel buffers. The final export
    /// still validates the original file rather than trusting the hint.
    pub fn read<R: std::io::BufRead + std::io::Seek>(&mut self, name: &str, source: R) {
        if self.0.len() >= 256 || !valid_name(name) {
            return;
        }
        let format = if name.to_ascii_lowercase().ends_with(".png") {
            image::ImageFormat::Png
        } else {
            image::ImageFormat::Jpeg
        };
        if let Ok(size @ (1..=8192, 1..=8192)) =
            image::ImageReader::with_format(source, format).into_dimensions()
        {
            self.0.insert(name.into(), size);
        }
    }
    pub fn pdf(&mut self, name: &str, size: Option<(u32, u32)>) {
        if self.0.len() < 256 && pdf_figure(name) {
            if let Some(v @ (1..=8192, 1..=8192)) = size {
                self.0.insert(name.into(), v);
            }
        }
    }
    pub fn apply(self, files: &mut crate::Files) {
        if !self.0.is_empty() {
            files.insert(MEDIA_INPUT.into(), serde_json::to_string(&self.0).unwrap());
        }
    }
}

pub fn measure_attachments(
    source: &str,
    files: &mut crate::Files,
    assets: &std::collections::BTreeMap<String, Vec<u8>>,
    pdf_size: impl Fn(&[u8]) -> Option<(u32, u32)>,
) {
    if needs_dimensions(source) {
        let mut sizes = Dimensions::default();
        for (name, data) in assets {
            if pdf_figure(name) {
                sizes.pdf(name, pdf_size(data));
            } else {
                sizes.read(name, std::io::Cursor::new(data));
            }
        }
        sizes.apply(files);
    }
}

/// A PDF figure is a single page, with separate transport for its PNG
/// preview. Dropped raster images continue to use valid_name/matches_image.
pub fn pdf_figure(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| {
        ext.eq_ignore_ascii_case("pdf") && valid_name(&format!("{stem}.png"))
    })
}

pub fn valid_figure(name: &str) -> bool {
    valid_name(name) || pdf_figure(name)
}

pub fn figure_byte_limit(name: &str) -> usize {
    if pdf_figure(name) {
        MAX_PDF_FIGURE_BYTES
    } else {
        MAX_YUMARK_IMAGE_BYTES
    }
}

pub fn matches_figure(name: &str, bytes: &[u8]) -> bool {
    if pdf_figure(name) {
        bytes.len() <= MAX_PDF_FIGURE_BYTES && bytes.starts_with(b"%PDF-")
    } else {
        matches_image(name, bytes)
    }
}

pub fn valid_name(name: &str) -> bool {
    name.len() <= 255
        && !name.starts_with([' ', '.'])
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        && name.rsplit_once('.').is_some_and(|(_, ext)| {
            ["png", "jpg", "jpeg"]
                .iter()
                .any(|s| s.eq_ignore_ascii_case(ext))
        })
}

pub fn matches_image(name: &str, bytes: &[u8]) -> bool {
    valid_name(name)
        && bytes.len() <= MAX_YUMARK_IMAGE_BYTES
        && if name.to_ascii_lowercase().ends_with(".png") {
            bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        } else {
            bytes.starts_with(b"\xff\xd8\xff")
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_embedded_plots_do_not_increase_the_raster_or_preview_limit() {
        let mut bytes = vec![0; MAX_PDF_FIGURE_BYTES + 1];
        bytes[..5].copy_from_slice(b"%PDF-");
        assert_eq!(figure_byte_limit("plot.PDF"), MAX_PDF_FIGURE_BYTES);
        assert!(matches_figure("plot.PDF", &bytes[..MAX_PDF_FIGURE_BYTES]));
        assert!(!matches_figure("plot.pdf", &bytes));
        assert!(!matches_figure(
            "../plot.pdf",
            &bytes[..MAX_PDF_FIGURE_BYTES]
        ));
        assert_eq!(figure_byte_limit("plot.png"), MAX_YUMARK_IMAGE_BYTES);
        bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        assert!(!matches_figure(
            "plot.png",
            &bytes[..MAX_YUMARK_IMAGE_BYTES + 1]
        ));
        assert!(!matches_figure("plot.pdf", &bytes[..MAX_PDF_FIGURE_BYTES]));
    }

    #[test]
    fn placed_images_and_article_figures_share_the_same_header_measurements() {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(37, 41)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let assets = std::collections::BTreeMap::from([("fig.png".into(), bytes.into_inner())]);
        for source in [
            r#"\graphic("fig.png")"#,
            r#"\image_at(trim=crop(0, 0, 0.2, 0), 1, 2, 30, 20, "fig.png")"#,
        ] {
            let mut inputs = crate::Files::new();
            measure_attachments(source, &mut inputs, &assets, |_| None);
            assert_eq!(inputs[MEDIA_INPUT], r#"{"fig.png":[37,41]}"#);
        }
        assert!(!needs_dimensions("A manuscript without figures"));
    }
}
