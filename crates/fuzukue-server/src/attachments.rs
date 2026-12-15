use crate::service::{error, missing, Server};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use fuzukue_server_protocol::{
    Attachment, Request, Response, ATTACHMENT_CHUNK_SIZE, MAX_ATTACHMENT_SIZE,
};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::TempPath;
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom},
};

pub(crate) struct Upload {
    attachment: Attachment,
    file: File,
    temp: TempPath,
    written: u64,
}

pub(crate) fn path(home: &Path, file: &Attachment) -> PathBuf {
    let name = match file.media_type.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => file.name.rsplit_once('.').map_or("bin", |(_, ext)| ext),
    };
    let ext = if !name.is_empty()
        && name.len() <= 16
        && name.bytes().all(|c| c.is_ascii_alphanumeric())
    {
        name
    } else {
        "bin"
    };
    home.join("attachments").join(format!("{}.{ext}", file.id))
}

pub(crate) async fn handle(
    server: &Server,
    request: Request,
    upload: &mut Option<Upload>,
) -> Response {
    match transfer(server, request, upload).await {
        Ok(response) => response,
        Err(err) => {
            *upload = None;
            eprintln!("fuzukue-server attachment transfer: {err:#}");
            error("attachment_transfer", "Attachment transfer failed")
        }
    }
}

async fn transfer(
    server: &Server,
    request: Request,
    upload: &mut Option<Upload>,
) -> Result<Response> {
    let store = &server.store;
    Ok(match request {
        Request::ListAttachments { thread_id } => {
            if store.last_cursor(&thread_id)?.is_none() {
                return Ok(missing());
            }
            Response::Attachments {
                attachments: store.inbox(&thread_id)?,
            }
        }
        Request::BeginAttachment {
            thread_id,
            name,
            media_type,
            size,
        } => {
            if upload.is_some() {
                return Ok(error("invalid_upload", "Finish the current upload first"));
            }
            if size > MAX_ATTACHMENT_SIZE {
                return Ok(error("size_limit", "Attachments must be 50 MiB or smaller"));
            }
            if name.is_empty()
                || name.len() > 1024
                || name.contains('\0')
                || media_type.is_empty()
                || media_type.len() > 127
                || !media_type.bytes().all(|c| c.is_ascii_graphic())
            {
                return Ok(error("invalid_upload", "Invalid file name or media type"));
            }
            if store.last_cursor(&thread_id)?.is_none() {
                return Ok(missing());
            }
            let root = server.home.join("attachments");
            tokio::fs::create_dir_all(&root).await?;
            let (file, temp) = tempfile::Builder::new()
                .prefix(".upload-")
                .tempfile_in(root)?
                .into_parts();
            *upload = Some(Upload {
                attachment: Attachment {
                    id: store.new_attachment_id()?,
                    thread_id,
                    name,
                    media_type,
                    size,
                    uploaded_at: 0,
                },
                file: File::from_std(file),
                temp,
                written: 0,
            });
            Response::AttachmentUploadReady
        }
        Request::AppendAttachment { data } => {
            let Some(current) = upload.as_mut() else {
                return Ok(error("invalid_upload", "Begin an upload first"));
            };
            if data.len() > 4 * ATTACHMENT_CHUNK_SIZE / 3 {
                return Ok(error("size_limit", "Attachment chunk is too large"));
            }
            let Ok(bytes) = STANDARD.decode(data) else {
                return Ok(error(
                    "invalid_upload",
                    "Attachment data is not valid base64",
                ));
            };
            let written = current.written + bytes.len() as u64;
            if bytes.is_empty() || written > current.attachment.size {
                return Ok(error("invalid_upload", "Unexpected attachment chunk size"));
            }
            current.file.write_all(&bytes).await?;
            current.written = written;
            Response::AttachmentChunkAccepted
        }
        Request::FinishAttachment => {
            let Some(Upload {
                mut attachment,
                file,
                temp,
                written,
            }) = upload.take()
            else {
                return Ok(error("invalid_upload", "Begin an upload first"));
            };
            if written != attachment.size {
                drop(file);
                return Ok(error("invalid_upload", "The attachment is incomplete"));
            }
            file.sync_all().await?;
            drop(file);
            attachment.uploaded_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
            let destination = path(&server.home, &attachment);
            temp.persist_noclobber(&destination)?;
            if let Err(err) = store.insert_attachment(&attachment) {
                let _ = tokio::fs::remove_file(&destination).await;
                return Err(err);
            }
            Response::AttachmentStored { attachment }
        }
        Request::ReadAttachment {
            thread_id,
            attachment_id,
            offset,
        } => {
            let Some(attachment) = store.attachment(&thread_id, &attachment_id)? else {
                return Ok(error("not_found", "Unknown attachment"));
            };
            if offset > attachment.size {
                return Ok(error(
                    "invalid_offset",
                    "Attachment offset exceeds file size",
                ));
            }
            let mut file = File::open(path(&server.home, &attachment)).await?;
            file.seek(SeekFrom::Start(offset)).await?;
            let remaining = attachment.size - offset;
            let mut chunk = vec![0; remaining.min(ATTACHMENT_CHUNK_SIZE as u64) as usize];
            file.read_exact(&mut chunk)
                .await
                .context("Reading attachment payload")?;
            Response::AttachmentChunk {
                end: chunk.len() as u64 == remaining,
                data: STANDARD.encode(chunk),
            }
        }
        Request::RemoveAttachment {
            thread_id,
            attachment_id,
        } => {
            use crate::store::AttachmentRemoval;
            match store.remove_attachment(&thread_id, &attachment_id)? {
                AttachmentRemoval::Queued => return Ok(error("busy", "Cancel the pending message before removing its attachment")),
                AttachmentRemoval::Unlinked => {}
                AttachmentRemoval::Delete(file) => {
                    let path = path(&server.home, &file);
                    if let Err(err) = tokio::fs::remove_file(path).await {
                        ensure!(err.kind() == std::io::ErrorKind::NotFound, "{err}");
                    }
                }
            }
            Response::AttachmentRemoved
        }
        _ => unreachable!("only attachment requests use this handler"),
    })
}
