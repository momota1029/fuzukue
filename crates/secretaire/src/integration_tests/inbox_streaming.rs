use std::io::{Read, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use axum::{Extension, extract::ConnectInfo, http::{Request, StatusCode}};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use fuzukue_proto::{ATTACHMENT_CHUNK_BYTES, ClientMsg, Envelope, ServerEvent};
use sha2::{Digest, Sha256};
use tokio::io::DuplexStream;
use tokio::sync::mpsc;
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message};
use tower::ServiceExt;

use super::*;

type Socket = WebSocketStream<DuplexStream>;
const KEY: &str = "0123456789abcdef0123456789abcdef";

async fn connect(incoming: &mpsc::Sender<DuplexStream>, protocol: u32) -> Result<Socket> {
    let (client, server) = tokio::io::duplex(128 * 1024);
    incoming.send(server).await?;
    let (mut socket, _) = client_async("ws://localhost/ws", client).await?;
    send(&mut socket, &json!({"type":"hello","protocol":protocol,"resume_from":0})).await?;
    Ok(socket)
}

async fn send(socket: &mut Socket, message: &impl serde::Serialize) -> Result<()> {
    socket.send(Message::Text(serde_json::to_string(message)?.into())).await?;
    Ok(())
}

async fn chunk(socket: &mut Socket, id: u64, size: u64, offset: u64, bytes: &[u8], key: Option<&str>) -> Result<ServerEvent> {
    send(socket, &ClientMsg::UploadAttachment {
        id, name: "large.bin".into(), size, offset, data: STANDARD.encode(bytes),
        session: None, upload_key: key.map(str::to_owned),
    }).await?;
    loop {
        let frame = socket.next().await.context("Upload socket closed")??;
        let event = serde_json::from_str::<Envelope>(frame.to_text()?)?.event;
        match &event {
            ServerEvent::AttachmentProgress { id: current, .. }
            | ServerEvent::AttachmentUploaded { id: current, .. } if *current == id => return Ok(event),
            _ => {}
        }
    }
}

fn inbox_counts(inbox: &Path) -> Result<(usize, usize)> {
    let mut partials = 0;
    let mut saved = 0;
    for entry in walkdir::WalkDir::new(inbox).into_iter()
        .filter_entry(|entry| entry.file_name() != "upload-receipts")
    {
        let entry = entry?;
        if entry.file_type().is_file() {
            if entry.file_name().to_string_lossy().starts_with(".upload-") {
                partials += 1;
            } else {
                saved += 1;
            }
        }
    }
    Ok((partials, saved))
}

async fn expect_files(inbox: &Path, expected: (usize, usize)) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if inbox_counts(inbox)? == expected {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await?
}

#[tokio::test]
async fn inbox_upload_streams_sparse_file_and_recovers_after_disconnect() -> Result<()> {
    let project = TempProject::new()?;
    let server_state = tempfile::tempdir()?;
    crate::workspace_layout::initialize(project.path())?;
    let workspace = Arc::new(Workspace::new(
        project.path().canonicalize()?,
        "127.0.0.1:7878".into(),
        server_state.path().to_owned(),
        Arc::new(Hub::new()),
    ));
    let inbox = project.path().join(crate::workspace_layout::Layout::Private.uploads());
    let mut source = fs::File::create_new(project.path().join("source.bin"))?;
    let size = 320 * 1024 * 1024 + 19;
    source.set_len(size)?;
    source.write_all(b"start")?;
    source.seek(SeekFrom::End(-4))?;
    source.write_all(b"tail")?;
    drop(source);
    let mut source = fs::File::open(project.path().join("source.bin"))?;
    let state = &workspace.state_dir;

    let (incoming, peers) = mpsc::channel(2);
    let access = crate::remote::Access::new(project.path(), Default::default())?;
    let loopback: SocketAddr = "127.0.0.1:1234".parse()?;
    let router = crate::router(crate::App::fixture(workspace.clone()), Arc::new(access))
        .layer(Extension(ConnectInfo(loopback)));
    let server_router = router.clone();
    let server = tokio::spawn(async move { axum::serve(MemoryListener(peers), server_router).await });

    let result = tokio::time::timeout(Duration::from_secs(120), async {
        let protocol = fuzukue_proto::PROTOCOL_VERSION;
        let mut socket = connect(&incoming, protocol).await?;
        assert!(matches!(
            chunk(&mut socket, 1, u64::MAX, 0, b"x", None).await?,
            ServerEvent::AttachmentUploaded { error: Some(error), .. } if error.contains("\u{7a7a}\u{304d}\u{5bb9}\u{91cf}\u{304c}\u{4e0d}\u{8db3}")
        ));
        expect_files(&inbox, (0, 0)).await?;
        assert!(matches!(chunk(&mut socket, 2, size, 0, b"start", Some(KEY)).await?,
            ServerEvent::AttachmentProgress { offset: 5, .. }));
        expect_files(&inbox, (1, 0)).await?;
        send(&mut socket, &ClientMsg::CancelAttachment { id: 2 }).await?;
        expect_files(&inbox, (0, 0)).await?;

        assert!(matches!(chunk(&mut socket, 3, size, 0, b"start", Some(KEY)).await?,
            ServerEvent::AttachmentProgress { offset: 5, .. }));
        socket.close(None).await?;
        drop(socket);
        expect_files(&inbox, (0, 0)).await?;

        let mut socket = connect(&incoming, protocol).await?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0; ATTACHMENT_CHUNK_BYTES];
        let mut offset = 0;
        let path = loop {
            let count = (size - offset).min(buffer.len() as u64) as usize;
            source.read_exact(&mut buffer[..count])?;
            hasher.update(&buffer[..count]);
            let event = chunk(&mut socket, 4, size, offset, &buffer[..count], Some(KEY)).await?;
            offset += count as u64;
            if offset == size {
                let ServerEvent::AttachmentUploaded { path: Some(path), error: None, .. } = event else {
                    anyhow::bail!("Expected saved file at {offset}, got {event:?}");
                };
                break path;
            }
            assert!(matches!(event, ServerEvent::AttachmentProgress { offset: next, .. } if next == offset), "{event:?}");
        };
        let expected_digest = hasher.finalize();
        socket.close(None).await?;
        drop(socket);
        expect_files(&inbox, (0, 1)).await?;
        assert!(!project.path().join(&path).exists());
        assert!(!state.join(&path).exists());
        assert_eq!(fs::metadata(project.path().join(".fuzukue").join(&path))?.len(), size);
        let error = crate::with_attachments(project.path(), state, "", std::slice::from_ref(&path))
            .unwrap_err().to_string();
        assert!(error.contains("saved in the inbox") || error.contains("\u{53d7}\u{4fe1}\u{7bb1}\u{306b}\u{4fdd}\u{5b58}\u{6e08}\u{307f}"));

        // A lost final acknowledgement can be retried without publishing a second file.
        let mut socket = connect(&incoming, protocol).await?;
        assert!(matches!(chunk(&mut socket, 5, size, 0, b"start", Some(KEY)).await?,
            ServerEvent::AttachmentUploaded { path: Some(found), error: None, .. } if found == path));
        expect_files(&inbox, (0, 1)).await?;
        socket.close(None).await?;

        let response = router.clone().oneshot(Request::builder().uri(format!("/file?path={path}"))
            .body(axum::body::Body::empty())?).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-length"], size.to_string());
        let mut stream = response.into_body().into_data_stream();
        let mut got = Sha256::new();
        let mut downloaded = 0;
        while let Some(bytes) = stream.next().await {
            let bytes = bytes?;
            assert!(bytes.len() <= 64 * 1024);
            downloaded += bytes.len() as u64;
            got.update(&bytes);
        }
        assert_eq!(downloaded, size);
        assert_eq!(got.finalize(), expected_digest);

        let response = router.oneshot(Request::builder().method("HEAD").uri(format!("/file/{path}"))
            .body(axum::body::Body::empty())?).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-length"], size.to_string());

        let mut old = connect(&incoming, 5).await?;
        assert!(matches!(chunk(&mut old, 1, 0, 0, b"", None).await?,
            ServerEvent::AttachmentUploaded { path: Some(_), error: None, .. }));
        expect_files(&inbox, (0, 2)).await?;
        Ok::<_, anyhow::Error>(())
    }).await;
    server.abort();
    result?
}
