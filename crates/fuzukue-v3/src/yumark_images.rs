//! Limits and file checks for images placed on the paper surface.
pub const MAX_YUMARK_IMAGE_BYTES: usize = 4 * 1024 * 1024;
/// A transient layout hint, never a file created next to the manuscript.
pub const MEDIA_INPUT: &str = ".yumark-media";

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
) {
    if source.contains(r"\graphic(") {
        let mut sizes = Dimensions::default();
        for (name, data) in assets {
            sizes.read(name, std::io::Cursor::new(data));
        }
        sizes.apply(files);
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
