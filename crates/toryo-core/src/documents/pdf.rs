//! Extract only the requested pages. The viewer's 50 MiB full-file transfer is independent.
use super::{binary_type, read_error};
use crate::{CommandSession, Error, WorkspaceId};
use fuzukue_server_protocol::{DOCUMENT_CHUNK_BYTES, MAX_FILE_BYTES};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, Write};
use std::{fs, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command, sync::Semaphore, time::timeout};

const DECODER_BYTES: usize = 512 * 1024 * 1024;
static DECODERS: Semaphore = Semaphore::const_new(1);

impl CommandSession {
    /// One UTF-8 string per page, numbered from 1, both endpoints inclusive.
    pub async fn read_pdf_pages(
        &self,
        workspace: WorkspaceId,
        relative_path: String,
        first_page: u32,
        last_page: u32,
    ) -> Result<Vec<String>, Error> {
        if first_page == 0
            || last_page < first_page
            || last_page - first_page >= 16
            || last_page > i32::MAX as u32
        {
            return Err(Error::InvalidInput);
        }
        let file = self
            .call(move |core, actor| {
                let path = core.resolve_document_path(actor, &workspace, &relative_path)?;
                if binary_type(&path) != Some("application/pdf")
                    || !fs::symlink_metadata(&path).map_err(read_error)?.is_file()
                {
                    return Err(Error::InvalidInput);
                }
                fs::File::open(path).map_err(read_error)
            })
            .await?;
        timeout(Duration::from_secs(15), async {
            let _permit = DECODERS.acquire().await.map_err(|_| Error::Unavailable)?;
            let pages = extract(file, first_page, last_page).await?;
            if pages.len() != (last_page - first_page + 1) as usize {
                return Err(Error::InvalidInput);
            }
            Ok(pages)
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }

    /// Plans use the viewer's file limit and require the approved SHA-256.
    /// Decode the same bytes we hashed even if the file changes in place.
    /// Only one private, anonymous snapshot can be active at a time.
    pub async fn read_pdf_batch(
        &self,
        workspace: WorkspaceId,
        relative_path: String,
        revision: String,
        first: u32,
        last: u32,
    ) -> Result<Vec<String>, Error> {
        if first == 0
            || last < first
            || last - first >= 16
            || last > i32::MAX as u32
            || revision.len() != 64
            || !revision.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Error::InvalidInput);
        }
        timeout(Duration::from_secs(15), async {
            let permit = DECODERS.acquire().await.map_err(|_| Error::Unavailable)?;
            let (file, _permit) = self
                .call(move |core, actor| {
                    let path = core.resolve_document_path(actor, &workspace, &relative_path)?;
                    if binary_type(&path) != Some("application/pdf")
                        || !fs::symlink_metadata(&path).map_err(read_error)?.is_file()
                    {
                        return Err(Error::InvalidInput);
                    }
                    let mut input = fs::File::open(path)
                        .map_err(read_error)?
                        .take(MAX_FILE_BYTES + 1);
                    let mut snapshot = tempfile::tempfile()?;
                    let mut hash = Sha256::new();
                    let mut buffer = [0u8; 32768];
                    loop {
                        let count = input.read(&mut buffer).map_err(read_error)?;
                        if count == 0 {
                            break;
                        }
                        if input.limit() == 0 {
                            return Err(Error::DocumentTooLarge);
                        }
                        hash.update(&buffer[..count]);
                        snapshot.write_all(&buffer[..count])?;
                    }
                    if format!("{:x}", hash.finalize()) != revision {
                        return Err(Error::DocumentRevisionChanged);
                    }
                    snapshot.rewind()?;
                    Ok((snapshot, permit))
                })
                .await?;
            extract(file, first, last).await
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }
}

async fn extract(file: fs::File, first: u32, last: u32) -> Result<Vec<String>, Error> {
    let mut command = Command::new("pdftotext");
    command
        .args([
            "-f",
            &first.to_string(),
            "-l",
            &last.to_string(),
            "-enc",
            "UTF-8",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        // A seekable descriptor lets Poppler skip unrelated content in large PDFs.
        command.stdin(file).args(["/dev/fd/0", "-"]);
        // SAFETY: only change the child's resource limit before exec.
        unsafe {
            command.pre_exec(|| {
                let limit = libc::rlimit {
                    rlim_cur: DECODER_BYTES as _,
                    rlim_max: DECODER_BYTES as _,
                };
                if libc::setrlimit(libc::RLIMIT_AS, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    command
        .stdin(Stdio::piped())
        .args(["-", "-"])
        .creation_flags(0x08000000);
    let mut child = command.spawn().map_err(|_| Error::Unavailable)?;
    #[cfg(windows)]
    let _job = {
        // Don't send any PDF data until the Job has imposed the process memory limit.
        let job = crate::windows::Job::for_decoder(&child, DECODER_BYTES)?;
        let mut stdin = child.stdin.take().ok_or(Error::Unavailable)?;
        tokio::io::copy(&mut tokio::fs::File::from_std(file), &mut stdin).await?;
        job
    };
    let mut output = Vec::new();
    child
        .stdout
        .take()
        .ok_or(Error::Unavailable)?
        .take(DOCUMENT_CHUNK_BYTES as u64 + 1)
        .read_to_end(&mut output)
        .await?;
    if output.len() > DOCUMENT_CHUNK_BYTES {
        return Err(Error::DocumentTooLarge);
    }
    if !child.wait().await?.success() {
        return Err(Error::InvalidInput);
    }
    let text = String::from_utf8(output).map_err(|_| Error::InvalidInput)?;
    let pages: Vec<_> = text.split_terminator('\x0c').map(str::to_owned).collect();
    // Poppler silently clips the last page at EOF.
    if pages.is_empty() || pages.len() > (last - first + 1) as usize {
        return Err(Error::InvalidInput);
    }
    Ok(pages)
}
