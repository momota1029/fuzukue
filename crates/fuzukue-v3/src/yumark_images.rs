//! Limits and file checks for images placed on the paper surface.
pub const MAX_YUMARK_IMAGE_BYTES: usize = 4 * 1024 * 1024;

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
