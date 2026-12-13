use std::{net::SocketAddr, sync::Arc, time::Duration};

use anyhow::{ensure, Context as _, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_i18n::{FluentArgs, Locale};
use fuzukue_server_protocol::{
    Document, DocumentLocator, DocumentRecoveryNotice, DocumentSnapshot, DocumentWriteOutcome,
    Request, Response, FILE_CHUNK_BYTES, MAX_FILE_BYTES,
};
use gpui_kit::{Image, ImageFormat, RenderImage, SvgRenderer};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{document_browser::{list_environment_files, list_folder}, unexpected, wire};

pub(super) fn recovery_notice(locale: Locale, key: &str, notice: DocumentRecoveryNotice) -> String {
    let mut args = FluentArgs::new();
    args.set("path", notice.recovery_path);
    locale.format(key, &args)
}

pub(super) async fn write_document(
    address: SocketAddr,
    id: &str,
    expected_revision: String,
    text: String,
    locale: Locale,
) -> Result<DocumentWriteOutcome, String> {
    let operation_id = format!("{:032x}", rand::random::<u128>());
    let request = Request::WriteDocument {
        document_id: id.into(), operation_id: operation_id.clone(), expected_revision, text,
    };
    let unconfirmed = || locale.text("fuzukue-client-document-save-unconfirmed").to_owned();
    let mut connection = wire::Connection::open(address, &request).await.map_err(|_| unconfirmed())?;
    let response = smol::future::race(connection.receive(), async {
        smol::Timer::after(Duration::from_secs(30)).await;
        Err(anyhow::anyhow!("Document save confirmation timed out"))
    }).await;
    match response {
        Ok(Response::DocumentWrite { document_id, operation_id: receipt, outcome })
            if document_id == id && receipt == operation_id => Ok(outcome),
        Ok(Response::Error { code, .. }) if code == "toryo_unavailable" => Err(unconfirmed()),
        Ok(response) => Err(format!("{} {}",
            locale.text("fuzukue-client-document-save-error"), unexpected(response))),
        Err(_) => Err(unconfirmed()),
    }
}

/// Preserves the wire error code for callers with a localized preview status.
#[derive(Debug)]
pub(super) struct ReadResponseError {
    pub code: String,
    message: String,
}

impl std::fmt::Display for ReadResponseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ReadResponseError {}

fn read_response_error(response: Response) -> anyhow::Error {
    match response {
        Response::Error { code, message } => ReadResponseError { code, message }.into(),
        response => unexpected(response),
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct DocumentFile {
    pub id: String,
    pub locator: DocumentLocator,
}

impl From<&Document> for DocumentFile {
    fn from(document: &Document) -> Self {
        Self {
            id: document.id.clone(),
            locator: document.locator.clone(),
        }
    }
}

pub(super) enum Content {
    Text(DocumentSnapshot),
    Pdf {
        revision: String,
        bytes: Vec<u8>,
    },
    Image {
        revision: String,
        data: Arc<RenderImage>,
    },
}

#[derive(Clone, Copy)]
pub(super) enum Media {
    Text,
    Pdf,
    Image(ImageFormat),
}

impl DocumentFile {
    pub fn media(&self) -> Media {
        match self
            .locator
            .relative_path
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .as_deref()
        {
            Some("pdf") => Media::Pdf,
            Some("png") => Media::Image(ImageFormat::Png),
            Some("jpg" | "jpeg") => Media::Image(ImageFormat::Jpeg),
            Some("gif") => Media::Image(ImageFormat::Gif),
            Some("webp") => Media::Image(ImageFormat::Webp),
            _ => Media::Text,
        }
    }

    pub async fn resolve(address: SocketAddr, locator: DocumentLocator) -> Result<Self> {
        let folder = locator
            .relative_path
            .rsplit_once('/')
            .map_or("", |(folder, _)| folder);
        let entries = if locator.root_id == fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT {
            list_environment_files(address, &locator.toryo_id, &locator.relative_path).await?
        } else {
            list_folder(address, &locator.toryo_id, folder).await?
        };
        let windows_path = locator.root_id == fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT
            && (locator.relative_path.starts_with("//")
                || locator.relative_path.as_bytes().get(1..3) == Some(b":/"));
        let (id, relative_path) = entries.into_iter()
            .find_map(|entry| {
                let matches_path = entry.relative_path == locator.relative_path
                    || (windows_path && entry.relative_path.eq_ignore_ascii_case(&locator.relative_path));
                matches_path.then_some(entry.document_id).flatten()
                    .map(|id| (id, entry.relative_path))
            })
            .with_context(|| locator.relative_path.clone())?;
        Ok(Self { id, locator: DocumentLocator { relative_path, ..locator } })
    }

    pub async fn read(
        &self,
        address: SocketAddr,
        locale: Locale,
        svg_renderer: SvgRenderer,
    ) -> Result<Content> {
        match self.media() {
            Media::Text => Ok(Content::Text(self.read_text(address).await?)),
            media => {
                // A file can change between chunks. Start over with a fresh first chunk.
                for _ in 0..3 {
                    if let Some((revision, bytes)) = self.read_binary(address, locale).await? {
                        return match media {
                            Media::Pdf => Ok(Content::Pdf { revision, bytes }),
                            Media::Image(format) => {
                                let data = smol::unblock(move || {
                                    Image::from_bytes(format, bytes).to_image_data(svg_renderer)
                                })
                                .await?;
                                Ok(Content::Image { revision, data })
                            }
                            Media::Text => unreachable!("text documents use ReadDocument"),
                        };
                    }
                }
                anyhow::bail!("{}", locale.text("fuzukue-client-document-read-changed"))
            }
        }
    }

    pub async fn read_text(&self, address: SocketAddr) -> Result<DocumentSnapshot> {
        let request = Request::ReadDocument { document_id: self.id.clone() };
        match wire::command(address, &request).await? {
            Response::DocumentRead { document_id, snapshot }
                if document_id == self.id && snapshot.is_valid() => Ok(snapshot),
            response => Err(read_response_error(response)),
        }
    }

    async fn read_binary(
        &self,
        address: SocketAddr,
        locale: Locale,
    ) -> Result<Option<(String, Vec<u8>)>> {
        let invalid_chunk = locale.text("fuzukue-client-document-invalid-chunk");
        let expected_media = match self.media() {
            Media::Pdf => "application/pdf",
            Media::Image(format) => format.mime_type(),
            Media::Text => unreachable!("text documents use ReadDocument"),
        };
        let request = Request::ReadFileChunk {
            document_id: self.id.clone(),
            offset: 0,
        };
        let mut connection = wire::Connection::open(address, &request).await?;
        let mut response = connection.bounded_receive().await?;
        let mut bytes = Vec::new();
        let mut version = None;
        loop {
            let chunk = match response {
                Response::FileChunk { document_id, chunk } if document_id == self.id => chunk,
                // A concurrent truncation can make the next offset invalid.
                Response::Error { .. } if version.is_some() => return Ok(None),
                response => return Err(read_response_error(response)),
            };
            ensure!(
                chunk.offset == bytes.len() as u64
                    && chunk.size <= MAX_FILE_BYTES
                    && chunk.media_type == expected_media,
                "{invalid_chunk}"
            );
            let current = (chunk.revision, chunk.size, chunk.media_type);
            let expected = version.get_or_insert_with(|| current.clone());
            if *expected != current {
                return Ok(None);
            }
            let data = STANDARD.decode(chunk.data)?;
            ensure!(
                data.len() <= FILE_CHUNK_BYTES
                    && bytes.len() as u64 + data.len() as u64 <= chunk.size
                    && (!data.is_empty() || bytes.len() as u64 == chunk.size),
                "{invalid_chunk}"
            );
            bytes.extend(data);
            if bytes.len() as u64 == chunk.size {
                ensure!(
                    format!("{:x}", Sha256::digest(&bytes)) == expected.0,
                    "{invalid_chunk}"
                );
                return Ok(Some((current.0, bytes)));
            }
            response = connection
                .exchange(&Request::ReadFileChunk {
                    document_id: self.id.clone(),
                    offset: bytes.len() as u64,
                })
                .await?;
        }
    }

    pub async fn wait_for_change(&self, address: SocketAddr, revision: String) -> Result<()> {
        let request = Request::WatchFile {
            document_id: self.id.clone(),
            revision,
        };
        let mut connection = wire::Connection::open(address, &request).await?;
        match connection.receive().await? {
            Response::FileChanged { document_id, .. } if document_id == self.id => Ok(()),
            response => Err(unexpected(response)),
        }
    }
}

impl Content {
    pub fn revision(&self) -> &str {
        match self {
            Self::Text(snapshot) => &snapshot.revision,
            Self::Pdf { revision, .. } | Self::Image { revision, .. } => revision,
        }
    }
}
