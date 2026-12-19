//! A dedicated connection carries one image. The declared length and offset
//! bind the continuation frames to the preceding owner-authorized header.
use crate::{Request, DOCUMENT_FRAME_BYTES, FILE_CHUNK_BYTES};
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt as _, AsyncReadExt as _};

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

pub fn parts(bytes: &[u8]) -> impl Iterator<Item = Request> + '_ {
    bytes
        .chunks(FILE_CHUNK_BYTES)
        .enumerate()
        .map(|(i, chunk)| Request::YumarkImageData {
            offset: i * FILE_CHUNK_BYTES,
            data: STANDARD.encode(chunk),
        })
}

pub async fn receive(input: &mut (impl AsyncBufRead + Unpin), size: usize) -> Result<Vec<u8>> {
    ensure!(
        (1..=MAX_YUMARK_IMAGE_BYTES).contains(&size),
        "Invalid image size"
    );
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut bytes = Vec::new();
        let mut line = Vec::new();
        while bytes.len() < size {
            line.clear();
            (&mut *input)
                .take(DOCUMENT_FRAME_BYTES as u64)
                .read_until(b'\n', &mut line)
                .await?;
            ensure!(line.ends_with(b"\n"), "Missing or oversized image frame");
            let Request::YumarkImageData { offset, data } = serde_json::from_slice(&line)? else {
                anyhow::bail!("Expected an image continuation");
            };
            let next = (size - bytes.len()).min(FILE_CHUNK_BYTES);
            ensure!(
                offset == bytes.len() && data.len() == next.div_ceil(3) * 4,
                "Invalid image offset or size"
            );
            STANDARD.decode_vec(data, &mut bytes)?;
            ensure!(bytes.len() == offset + next, "Incomplete image");
        }
        Ok(bytes)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_image_basenames() {
        for name in ["花 1.PNG", "a.b_Jpg-1.JpEg", "x.jpg"] {
            assert!(valid_name(name));
        }
        for name in [
            ".hidden.png",
            " a.jpg",
            "a\\b.jpg",
            "a/b.jpg",
            "../a.png",
            "a:x.jpg",
            "x.pdf",
            "x.png\n",
        ] {
            assert!(!valid_name(name));
        }
    }

    #[test]
    fn full_sized_upload_fits_frames() {
        let data = vec![9; MAX_YUMARK_IMAGE_BYTES];
        let mut length = 0;
        for part in parts(&data) {
            assert!(serde_json::to_vec(&part).unwrap().len() < DOCUMENT_FRAME_BYTES);
            let Request::YumarkImageData { data, offset } = part else {
                unreachable!()
            };
            assert_eq!(offset, length);
            length += STANDARD.decode(data).unwrap().len();
        }
        assert_eq!(length, MAX_YUMARK_IMAGE_BYTES);
    }
}
