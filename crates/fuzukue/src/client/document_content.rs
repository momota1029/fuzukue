use std::{net::SocketAddr, sync::Arc, time::Duration};

use anyhow::{ensure, Context as _, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_i18n::{FluentArgs, Locale};
use fuzukue_server_protocol::{
    Document, DocumentLocator, DocumentRecoveryNotice, DocumentSnapshot, DocumentWriteOutcome,
    negotiation::WritingCapabilities, PdfRevision, Request, Response, FILE_CHUNK_BYTES, MAX_FILE_BYTES,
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
    if !fuzukue_server_protocol::valid_document_text(&text) {
        return Err(locale.text("fuzukue-client-document-invalid-text").into());
    }
    let operation_id = format!("{:032x}", rand::random::<u128>());
    let request = Request::WriteDocument {
        document_id: id.into(), operation_id: operation_id.clone(), expected_revision, text,
    };
    let unconfirmed = || locale.text("fuzukue-client-document-save-unconfirmed").to_owned();
    let update = || locale.text("fuzukue-client-document-old-limit").to_owned();
    let mut connection = wire::Connection::connect(address).await.map_err(|_| unconfirmed())?;
    if request.writing_capability().is_some() && !connection.writing().large_documents {
        return Err(update());
    }
    connection.send(&request).await.map_err(|_| unconfirmed())?;
    let response = smol::future::race(connection.receive_document(), async {
        smol::Timer::after(Duration::from_secs(30)).await;
        Err(anyhow::anyhow!("Document save confirmation timed out"))
    }).await;
    match response {
        Ok(Response::DocumentWrite { document_id, operation_id: receipt, outcome })
            if document_id == id && receipt == operation_id => {
                // Older servers (or an older Toryo behind a new server) only
                // return the revision. A follow-up read is for comparison only.
                if let DocumentWriteOutcome::RevisionChanged { current_revision, latest } = outcome {
                    let snapshot = latest.map(|text| DocumentSnapshot { text, revision: current_revision.clone() })
                        .filter(DocumentSnapshot::is_valid);
                    let current = match snapshot {
                        Some(snapshot) => Some(snapshot),
                        None => read_snapshot(address, id).await.ok(),
                    };
                    return Ok(match current {
                        Some(snapshot) => DocumentWriteOutcome::RevisionChanged {
                            current_revision: snapshot.revision, latest: Some(snapshot.text),
                        },
                        None => DocumentWriteOutcome::RevisionChanged { current_revision, latest: None },
                    });
                }
                Ok(outcome)
            }
        Ok(Response::Error { code, .. }) if code == "unsupported_capability" => Err(update()),
        Ok(Response::Error { code, .. }) if code == "toryo_unavailable" => Err(unconfirmed()),
        Ok(response) => Err(format!("{} {}",
            locale.text("fuzukue-client-document-save-error"), unexpected(response))),
        Err(_) => Err(unconfirmed()),
    }
}

async fn read_snapshot(address: SocketAddr, id: &str) -> Result<DocumentSnapshot> {
    let request = Request::ReadDocument { document_id: id.into() };
    match wire::command(address, &request).await? {
        Response::DocumentRead { document_id, snapshot }
            if document_id == id && snapshot.is_valid() => Ok(snapshot),
        response => Err(read_response_error(response)),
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

// A range read can also mean an older server or Toryo. Never infer
// editability from the length of a reassembled read-only snapshot.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TextAccess {
    Edit,
    View,
}

pub(super) enum Content {
    Text(DocumentSnapshot, TextAccess),
    Pdf {
        revision: String,
        pdf_revision: Option<PdfRevision>,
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
    /// A project listing is addressed by host. Confirm the ID still belongs
    /// to this exact workspace and path before following a PDF association.
    pub(super) async fn verify_locator(&self, address: SocketAddr) -> Result<()> {
        let request = Request::GetDocument {
            document_id: self.id.clone(),
        };
        match wire::command(address, &request).await? {
            Response::Document { document }
                if document.id == self.id && document.locator == self.locator =>
            {
                Ok(())
            }
            _ => anyhow::bail!("The document location changed"),
        }
    }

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
            Media::Text => match self.read_text(address).await {
                Err(error) if error.downcast_ref::<ReadResponseError>()
                    .is_some_and(|error| error.code == "file_too_large") => {
                    self.read_view_text(address, locale.text("fuzukue-client-document-invalid-chunk")).await.map(|s| Content::Text(s, TextAccess::View))
                }
                result => result.map(|s| Content::Text(s, TextAccess::Edit)),
            },
            media => {
                // A file can change between chunks. Start over with a fresh first chunk.
                for _ in 0..3 {
                    if let Some((revision, bytes, pdf_revision)) = self.read_binary(address, locale).await? {
                        return match media {
                            Media::Pdf => Ok(Content::Pdf { revision, pdf_revision, bytes }),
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

    // Keep read_text strict for editable inputs. Only read-only consumers assemble ranges.
    pub(super) async fn read_view_text(&self, address: SocketAddr, invalid: &str) -> Result<DocumentSnapshot> {
        use fuzukue_server_protocol::DOCUMENT_CHUNK_BYTES;
        let mut connection = wire::Connection::connect(address).await?;
        let mut text = String::new();
        let mut revision = None;
        let mut total = None;
        loop {
            let offset = text.len();
            let response = connection.exchange(&Request::ReadDocumentRange {
                document_id: self.id.clone(), offset, length: DOCUMENT_CHUNK_BYTES,
                revision: revision.clone(),
            }).await?;
            let chunk = match response {
                Response::DocumentRangeRead { document_id, chunk } if document_id == self.id => chunk,
                response => return Err(read_response_error(response)),
            };
            ensure!(chunk.matches_request(offset, DOCUMENT_CHUNK_BYTES, revision.as_deref())
                && *total.get_or_insert(chunk.total_bytes) == chunk.total_bytes, "{invalid}");
            if offset == 0 {
                text.try_reserve_exact(chunk.total_bytes)?;
            }
            text.push_str(&chunk.text);
            if !chunk.has_more {
                let snapshot = DocumentSnapshot::new(text);
                ensure!(snapshot.revision == chunk.revision, "{invalid}");
                return Ok(snapshot);
            }
            revision = Some(chunk.revision);
        }
    }

    pub async fn read_text(&self, address: SocketAddr) -> Result<DocumentSnapshot> {
        read_snapshot(address, &self.id).await
    }

    /// WatchFile only sees the PDF hash. Inspect the current sidecar identity
    /// after a missing-location error without downloading the entire PDF.
    pub(super) async fn current_pdf_build(&self, address: SocketAddr) -> Result<Option<PdfRevision>> {
        let request = Request::ReadFileChunk { document_id: self.id.clone(), offset: 0 };
        match wire::command(address, &request).await? {
            Response::FileChunk { document_id, chunk }
                if document_id == self.id && chunk.offset == 0 && chunk.media_type == "application/pdf"
                    && chunk.pdf_revision.as_ref().is_none_or(|build| build.pdf_sha256 == chunk.revision) =>
            {
                Ok(chunk.pdf_revision)
            }
            response => Err(read_response_error(response)),
        }
    }

    pub(super) async fn read_binary(
        &self,
        address: SocketAddr,
        locale: Locale,
    ) -> Result<Option<(String, Vec<u8>, Option<PdfRevision>)>> {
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
        let mut connection = wire::Connection::connect(address).await?;
        let mut streaming = connection.supports(fuzukue_server_protocol::negotiation::FILE_STREAM) == Some(true);
        let mut response = if streaming {
            let response = connection.exchange(&Request::ReadFileStream { document_id: self.id.clone() }).await?;
            if matches!(&response, Response::Error { code, .. } if code == "unsupported_capability") {
                // A current server can still be routing to a legacy Toryo.
                streaming = false;
                connection = wire::Connection::connect(address).await?;
                connection.exchange(&request).await?
            } else {
                response
            }
        } else {
            connection.exchange(&request).await?
        };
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
            ensure!(
                chunk.pdf_revision.as_ref().is_none_or(|build| {
                    chunk.media_type == "application/pdf" && build.pdf_sha256 == chunk.revision
                }),
                "{invalid_chunk}"
            );
            let current = (chunk.revision, chunk.size, chunk.media_type, chunk.pdf_revision);
            let expected = version.get_or_insert_with(|| current.clone());
            if *expected != current {
                return Ok(None);
            }
            if bytes.is_empty() {
                // Avoid doubling the buffer at the end of a large PDF transfer.
                bytes.try_reserve_exact(chunk.size as usize)?;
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
                return Ok(Some((current.0, bytes, current.3)));
            }
            response = if streaming {
                connection.bounded_receive().await?
            } else {
                connection.exchange(&Request::ReadFileChunk {
                    document_id: self.id.clone(),
                    offset: bytes.len() as u64,
                }).await?
            };
        }
    }

    pub async fn wait_for_change(
        &self,
        address: SocketAddr,
        revision: String,
        connected: impl FnOnce(WritingCapabilities),
    ) -> Result<()> {
        let request = Request::WatchFile {
            document_id: self.id.clone(),
            revision,
        };
        let mut connection = wire::Connection::open(address, &request).await?;
        connected(connection.writing());
        match connection.receive().await? {
            Response::FileChanged { document_id, .. } if document_id == self.id => Ok(()),
            response => Err(unexpected(response)),
        }
    }
}

impl Content {
    pub fn revision(&self) -> &str {
        match self {
            Self::Text(snapshot, _) => &snapshot.revision,
            Self::Pdf { revision, .. } | Self::Image { revision, .. } => revision,
        }
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    use fuzukue_server_protocol::{negotiation::{Hello, FILE_STREAM}, FileChunk};
    use smol::{io::{AsyncBufReadExt, AsyncWriteExt, BufReader}, net::TcpListener};

    #[test]
    fn legacy_peer_never_receives_the_large_draft() {
        smol::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = async {
                let mut peer = BufReader::new(listener.accept().await.unwrap().0);
                let mut line = String::new();
                peer.read_line(&mut line).await.unwrap();
                let Request::Hello { offer } = serde_json::from_str(&line).unwrap() else { panic!() };
                let ack = Hello::local(&[]).negotiate(&offer).unwrap();
                let reply = serde_json::to_string(&Response::HelloAck { ack }).unwrap();
                peer.get_mut().write_all(format!("{reply}\n").as_bytes()).await.unwrap();
                line.clear();
                assert_eq!(peer.read_line(&mut line).await.unwrap(), 0);
            };
            let locale = Locale::JAPANESE;
            let client = write_document(address, "paper", "a".repeat(64), "文".repeat(30_000), locale);
            let (_, result) = smol::future::zip(server, client).await;
            assert_eq!(result.unwrap_err(), locale.text("fuzukue-client-document-old-limit"));
        });
    }

    #[test]
    fn file_stream_checks_final_hash_and_falls_back_only_before_the_first_chunk() {
        smol::block_on(async {
            for mode in ["stream", "bad_hash", "legacy_server", "legacy_toryo", "build", "bad_build", "new_sidecar"] {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let address = listener.local_addr().unwrap();
                let server = async {
                    let mut fallback = false;
                    loop {
                        let mut peer = BufReader::new(listener.accept().await.unwrap().0);
                        let mut line = String::new();
                        peer.read_line(&mut line).await.unwrap();
                        let Request::Hello { offer } = serde_json::from_str(&line).unwrap() else { panic!() };
                        let caps: &[&str] = if mode == "legacy_server" { &[] } else { &[FILE_STREAM] };
                        let ack = Hello::local(caps).negotiate(&offer).unwrap();
                        let reply = serde_json::to_string(&Response::HelloAck { ack }).unwrap();
                        peer.get_mut().write_all(format!("{reply}\n").as_bytes()).await.unwrap();
                        let stream = !caps.is_empty() && !fallback;
                        if stream {
                            line.clear();
                            peer.read_line(&mut line).await.unwrap();
                            assert!(matches!(serde_json::from_str(&line).unwrap(), Request::ReadFileStream { .. }));
                            if mode == "legacy_toryo" {
                                peer.get_mut().write_all(b"{\"type\":\"error\",\"code\":\"unsupported_capability\",\"message\":\"old\"}\n").await.unwrap();
                                fallback = true;
                                continue;
                            }
                        }
                        for (offset, data) in [(0, b"abc"), (3, b"def")] {
                            if !stream {
                                line.clear();
                                peer.read_line(&mut line).await.unwrap();
                                assert!(matches!(serde_json::from_str(&line).unwrap(), Request::ReadFileChunk { offset: pos, .. } if pos == offset));
                            }
                            let hash = if mode == "bad_hash" { b"ABCDEF" } else { b"abcdef" };
                            let reply = Response::FileChunk { document_id: "d".into(), chunk: FileChunk {
                                offset, data: STANDARD.encode(data), size: 6, media_type: "application/pdf".into(),
                                revision: format!("{:x}", Sha256::digest(hash)),
                                pdf_revision: match mode {
                                    "bad_build" => Some(PdfRevision::from_build(b"other", b"sync")),
                                    "new_sidecar" if offset > 0 => Some(PdfRevision::from_build(hash, b"new")),
                                    "build" | "new_sidecar" => Some(PdfRevision::from_build(hash, b"sync")),
                                    _ => None,
                                },
                            }};
                            let reply = serde_json::to_string(&reply).unwrap();
                            peer.get_mut().write_all(format!("{reply}\n").as_bytes()).await.unwrap();
                        }
                        break;
                    }
                };
                let file = DocumentFile { id: "d".into(), locator: DocumentLocator {
                    toryo_id: "fixture".into(), root_id: "root".into(), relative_path: "test.pdf".into(),
                }};
                let (_, result) = smol::future::race(
                    smol::future::zip(server, file.read_binary(address, Locale::JAPANESE)),
                    async { smol::Timer::after(Duration::from_secs(4)).await; panic!("Timed out: {mode}") },
                ).await;
                match mode {
                    "bad_hash" | "bad_build" => assert!(result.is_err()),
                    "new_sidecar" => assert!(result.unwrap().is_none()),
                    _ => {
                        let (_, bytes, build) = result.unwrap().unwrap();
                        assert_eq!(bytes, b"abcdef");
                        assert_eq!(build, (mode == "build").then(|| PdfRevision::from_build(&bytes, b"sync")));
                    }
                }
            }
        });
    }
}
