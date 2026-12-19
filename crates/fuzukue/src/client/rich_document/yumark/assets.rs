//! Use a dedicated connection for each complete image. No client-side disk
//! fallback: the document locator belongs to the host, not to the viewer.
use crate::{document_content::DocumentFile, wire::Connection};
use anyhow::{bail, ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_server_protocol::{
    yumark_images::{matches_image, parts, valid_name},
    Request, Response, FILE_CHUNK_BYTES, MAX_YUMARK_IMAGE_BYTES,
};
use sha2::{Digest as _, Sha256};
use std::{net::SocketAddr, time::Duration};

async fn deadline<T>(work: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    smol::future::race(work, async {
        smol::Timer::after(Duration::from_secs(60)).await;
        bail!("Image transfer timed out")
    })
    .await
}

pub(super) async fn import(
    address: SocketAddr,
    file: &DocumentFile,
    name: &str,
    bytes: &[u8],
) -> Result<String> {
    ensure!(matches_image(name, bytes), "Invalid image");
    deadline(async {
        let mut connection = Connection::open(
            address,
            &Request::ImportYumarkImage {
                document_id: file.id.clone(),
                locator: file.locator.clone(),
                name: name.to_owned(),
                size: bytes.len(),
            },
        )
        .await?;
        for part in parts(bytes) {
            connection.send(&part).await?;
        }
        match connection.receive_document().await? {
            Response::YumarkImageImported { name } if matches_image(&name, bytes) => Ok(name),
            Response::Error { message, .. } => bail!("{message}"),
            _ => bail!("Invalid image import acknowledgement"),
        }
    })
    .await
}

pub(super) async fn read(address: SocketAddr, file: &DocumentFile, name: &str) -> Result<Vec<u8>> {
    ensure!(valid_name(name), "Invalid image name");
    deadline(async {
        let mut connection = Connection::open(
            address,
            &Request::ReadYumarkImage {
                document_id: file.id.clone(),
                locator: file.locator.clone(),
                name: name.to_owned(),
            },
        )
        .await?;
        let mut bytes = Vec::new();
        let mut version = None;
        loop {
            let chunk = match connection.receive_document().await? {
                Response::FileChunk { document_id, chunk } if document_id == file.id => chunk,
                Response::Error { message, .. } => bail!("{message}"),
                _ => bail!("Invalid image response"),
            };
            ensure!(
                chunk.offset == bytes.len() as u64
                    && chunk.size > chunk.offset
                    && chunk.size <= MAX_YUMARK_IMAGE_BYTES as u64
                    && chunk.pdf_revision.is_none()
                    && matches!(chunk.media_type.as_str(), "image/png" | "image/jpeg"),
                "Invalid image chunk"
            );
            let current = (chunk.size, chunk.revision, chunk.media_type);
            let expected = version.get_or_insert_with(|| current.clone());
            ensure!(*expected == current, "Inconsistent image response");
            let next = (chunk.size as usize - bytes.len()).min(FILE_CHUNK_BYTES);
            ensure!(
                chunk.data.len() == next.div_ceil(3) * 4,
                "Invalid image length"
            );
            STANDARD.decode_vec(chunk.data, &mut bytes)?;
            ensure!(
                bytes.len() == chunk.offset as usize + next,
                "Incomplete image chunk"
            );
            if bytes.len() == chunk.size as usize {
                ensure!(
                    matches_image(name, &bytes)
                        && format!("{:x}", Sha256::digest(&bytes)) == expected.1,
                    "Invalid image contents"
                );
                return Ok(bytes);
            }
        }
    })
    .await
}
