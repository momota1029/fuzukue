mod pool;
pub(crate) use pool::command;
pub(crate) use pool::{put_models, take_models};
use std::{net::SocketAddr, time::{Duration, Instant}};

use super::remote_enrollment;
use anyhow::{bail, Context, Result};
use fuzukue_server_protocol::{
    negotiation::{self, Hello, HelloAck},
    Request, Response,
};
use smol::{
    future::race,
    io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader},
    net::TcpStream,
    Timer,
};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);

pub(super) trait WireStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> WireStream for T {}

pub(crate) struct Connection {
    stream: BufReader<Box<dyn WireStream>>,
    peer: Option<HelloAck>,
    enrolled: bool,
    timing: Option<std::collections::VecDeque<(String, Instant, usize)>>,
}

// A live UI connection belongs to this post until the desk finishes.
// Older clients and servers retain the one-shot paper protocol.
pub(super) async fn post(
    address: SocketAddr, source: Option<&fuzukue_server_protocol::EditorTab>, request: Request,
) -> Result<(Response, Option<Connection>)> {
    let Some(source) = source.filter(|_| matches!(request, Request::PostMessage { .. })) else {
        return Ok((command(address, &request).await?, None));
    };
    let mut stream = Connection::connect(address).await?;
    if stream.supports(negotiation::DESK_PAPERS) != Some(true) {
        return Ok((stream.exchange(&request).await?, None));
    }
    let Request::PostMessage { thread_id, client_request_id, text, attachment_ids } = request else {
        unreachable!()
    };
    anyhow::ensure!(matches!(&source.target, fuzukue_server_protocol::EditorTabTarget::Conversation { thread_id: id } if id == &thread_id),
        "Conversation changed before sending");
    let response = stream.exchange(&Request::PostFromEditorTab {
        source: source.clone(), client_request_id, text, attachment_ids,
    }).await?;
    Ok((response, Some(stream)))
}

impl Connection {
    pub(crate) async fn open(address: SocketAddr, request: &Request) -> Result<Self> {
        let mut connection = Self::connect(address).await?;
        connection.send(request).await?;
        Ok(connection)
    }

    pub(crate) async fn connect(address: SocketAddr) -> Result<Self> {
        let start = Instant::now();
        let remote = remote_enrollment::configured();
        if let Some(remote) = remote {
            remote.wait(address).await?;
        }
        let connect = async {
            let stream = TcpStream::connect(address)
                .await
                .with_context(|| format!("Connecting to {address}"))?;
            stream.set_nodelay(true)?;
            match remote {
                Some(remote) => remote.stream(stream).await,
                None => Ok(Box::new(stream) as Box<dyn WireStream>),
            }
        };
        let stream = match remote {
            Some(remote) => {
                let result = race(connect, async {
                    Timer::after(fuzukue_server_protocol::enrollment::IO_TIMEOUT).await;
                    Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "Remote server authentication timed out",
                    )
                    .into())
                })
                .await;
                remote.observe(&result);
                result?
            }
            None => bounded(connect).await??,
        };
        let mut connection = Self {
            stream: BufReader::new(stream),
            peer: None,
            enrolled: remote.is_some(),
            timing: fuzukue_server_protocol::trace_ms().then(Default::default),
        };
        if connection.timing.is_some() {
            eprintln!("wire_connect elapsed_ms={:.3}", start.elapsed().as_secs_f64() * 1000.);
        }
        let offer = Hello::local(&[
            negotiation::DOCUMENT_EVENTS,
            negotiation::DURABLE_REPLAY,
            negotiation::CONVERSATION_MODEL_CHOICES,
            negotiation::CONVERSATION_MODEL_SETTINGS,
            negotiation::ROLE_MODEL_SETTINGS, negotiation::ROLE_MODEL_FAST,
            negotiation::ROLE_MODEL_STREAM,
            negotiation::CHAT_DEFAULTS, negotiation::TORYO_WORKSPACE_SLOTS,
            negotiation::REGENERATE_REPLY,
            negotiation::CONVERSATION_ALERTS,
            negotiation::CHAT_TITLE_UPDATES,
            negotiation::THREAD_HISTORY_PAGES,
            negotiation::FILE_STREAM, negotiation::PDF_BATCH,
            negotiation::CREATE_FILE_PROTOCOL,
            negotiation::TAB_WORK_EVENTS, negotiation::DESK_PAPERS, negotiation::DESK_UI,
            negotiation::DESK_REPLY_PREVIEW, negotiation::DESK_YUMARK_APP,
            negotiation::CHAT_FOLLOWUPS,
            negotiation::RESEARCH_DESK,
            negotiation::BREAK_CHAT,
            negotiation::PLAN_DISPATCH,
            negotiation::RESEARCH_OVERVIEW,
            negotiation::DESK_ACTIVITY, negotiation::JOB_ORCHESTRATION,
            negotiation::CLIENT_PUSH_UPDATE,
            negotiation::MANAGED_UPDATE,
        ]).with_writing();
        match connection
            .exchange(&Request::Hello {
                offer: offer.clone(),
            })
            .await?
        {
            Response::HelloAck { ack } if offer.accepts(&ack) => connection.peer = Some(ack),
            // Version 1 responds to unknown operations and keeps the connection open.
            Response::Error { code, .. } if code == "invalid_request" && remote.is_none() => {}
            Response::Error { code, message } => bail!("{code}: {message}"),
            _ => bail!("Invalid fuzukue-server handshake"),
        }
        #[cfg(feature = "dev-relay")]
        if connection.enrolled {
            super::client_push::dev::reconnected();
        }
        Ok(connection)
    }

    pub(crate) fn supports(&self, capability: &str) -> Option<bool> {
        self.peer.as_ref().map(|ack| ack.supports(capability))
    }

    pub(crate) fn writing(&self) -> negotiation::WritingCapabilities {
        self.peer.as_ref().map(HelloAck::writing).unwrap_or_default()
    }

    pub(crate) async fn exchange(&mut self, request: &Request) -> Result<Response> {
        self.send(request).await?;
        if matches!(request, Request::ReadDocument { .. } | Request::ReadDocumentRange { .. }
            | Request::GetDocumentEditProposal { .. } | Request::PreviewDocumentEdit { .. }
            | Request::WriteDocument { .. } | Request::PostDocumentEdit { .. })
        {
            bounded(self.receive_document()).await?
        } else {
            self.bounded_receive().await
        }
    }

    pub(crate) async fn bounded_receive(&mut self) -> Result<Response> {
        bounded(self.receive()).await?
    }

    pub(crate) async fn ui_receipt(&mut self, receipt: &fuzukue_server_protocol::ui::Receipt) -> Result<()> {
        let mut bytes = serde_json::to_vec(receipt)?;
        bytes.push(b'\n');
        let stream = self.stream.get_mut();
        bounded(async {
            stream.write_all(&bytes).await?;
            stream.flush().await
        }).await??;
        Ok(())
    }

    pub(crate) async fn send(&mut self, request: &Request) -> Result<()> {
        self.send_batch(std::slice::from_ref(request)).await
    }

    /// Bundle only small, ordered requests. The caller owns all matching replies.
    pub(crate) async fn send_batch(&mut self, requests: &[Request]) -> Result<()> {
        let mut buffer = Vec::with_capacity(128 * requests.len());
        for request in requests {
            self.append_request(&mut buffer, request)?;
        }
        let stream = self.stream.get_mut();
        bounded(async {
            stream.write_all(&buffer).await?;
            stream.flush().await
        }).await??;
        if self.timing.is_some() && requests.len() > 1 {
            eprintln!("wire_batch requests={} bytes={}", requests.len(), buffer.len());
        }
        Ok(())
    }

    fn append_request(&mut self, buffer: &mut Vec<u8>, request: &Request) -> Result<()> {
        if matches!(request, Request::ResearchOverview { .. })
            && self.supports(negotiation::RESEARCH_OVERVIEW) != Some(true)
        {
            anyhow::bail!("Server update required for the research overview");
        }
        if matches!(request, Request::ResearchDesk { action, .. } if action.needs_break_chat())
            && self.supports(negotiation::BREAK_CHAT) != Some(true)
        {
            anyhow::bail!("Server update required for break chat");
        }
        if matches!(request, Request::ResearchDesk { action, .. } if action.needs_plan_dispatch())
            && self.supports(negotiation::PLAN_DISPATCH) != Some(true)
        {
            anyhow::bail!("Server update required for plan dispatch");
        }
        if matches!(request, Request::ResearchDesk { .. })
            && self.supports(negotiation::RESEARCH_DESK) != Some(true)
        {
            anyhow::bail!("Server update required for research questions");
        }
        if matches!(request, Request::ChangeFollowup { .. })
            && self.supports(negotiation::CHAT_FOLLOWUPS) != Some(true)
        {
            anyhow::bail!("Server update required to queue follow-ups");
        }
        if matches!(request, Request::CreateFile { .. })
            && self.supports(negotiation::CREATE_FILE_PROTOCOL) != Some(true)
        {
            anyhow::bail!("Server update required to create files");
        }
        let started = Instant::now();
        if let Some(capability) = request.writing_capability() {
            anyhow::ensure!(self.writing().supports(capability), "{capability} was not negotiated");
        }
        let legacy = self
            .peer
            .as_ref()
            .filter(|ack| !ack.supports(negotiation::DOCUMENT_EVENTS))
            .and_then(|_| match request {
                Request::GetThreadWithDocumentEvents { thread_id } => Some(Request::GetThread {
                    thread_id: thread_id.clone(),
                }),
                Request::SubscribeEditorTabWithDocumentEvents {
                    tab,
                    thread_id,
                    after,
                } => Some(Request::SubscribeEditorTab {
                    tab: tab.clone(),
                    thread_id: thread_id.clone(),
                    after: *after,
                }),
                _ => None,
            });
        let offset = buffer.len();
        serde_json::to_writer(&mut *buffer, legacy.as_ref().unwrap_or(request))?;
        buffer.push(b'\n');
        if matches!(request, Request::ResearchDesk {
            action: fuzukue_server_protocol::research_desk::ResearchAction::Save { .. }, ..
        }) && buffer.len() - offset > fuzukue_server_protocol::research_desk::MAX_SAVE_BYTES {
            buffer.truncate(offset);
            bail!("Question save exceeds 16 KiB");
        }
        if buffer.len() - offset > fuzukue_server_protocol::DOCUMENT_FRAME_BYTES {
            buffer.truncate(offset);
            bail!("Request exceeds the server's 1 MiB frame limit");
        }
        if let Some(queue) = &mut self.timing {
            let line = &buffer[offset..];
            // Only the operation tag from our own serialized enum. Never
            // include paths, credentials, document text or server messages.
            let op = line.strip_prefix(b"{\"op\":\"")
                .and_then(|tag| tag.split(|&b| b == b'"').next())
                .and_then(|tag| std::str::from_utf8(tag).ok()).unwrap_or("unknown");
            queue.push_back((op.to_owned(), started, line.len()));
        }
        Ok(())
    }

    pub(crate) async fn receive_document(&mut self) -> Result<Response> {
        self.receive_line(fuzukue_server_protocol::DOCUMENT_FRAME_BYTES as u64).await
    }

    pub(crate) async fn receive(&mut self) -> Result<Response> {
        self.receive_line(u64::MAX).await
    }

    async fn receive_line(&mut self, limit: u64) -> Result<Response> {
        use smol::io::AsyncReadExt as _;
        let mut line = String::new();
        if (&mut self.stream).take(limit).read_line(&mut line).await? == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "fuzukue-server closed the connection",
            )
            .into());
        }
        anyhow::ensure!(line.ends_with('\n'), "Incomplete or oversized server response");
        let received = Instant::now();
        let response = serde_json::from_str(&line).context("Reading a fuzukue-server response")?;
        if let Some(queue) = &mut self.timing {
            if let Some((op, start, sent)) = queue.pop_front() {
                eprintln!("wire_request op={op} sent_bytes={sent} received_bytes={} elapsed_ms={:.3} decode_ms={:.3}",
                    line.len(), start.elapsed().as_secs_f64() * 1000., received.elapsed().as_secs_f64() * 1000.);
            } else {
                eprintln!("wire_frame received_bytes={} decode_ms={:.3}",
                    line.len(), received.elapsed().as_secs_f64() * 1000.);
            }
        }
        Ok(response)
    }
}

pub(super) fn transient(error: &anyhow::Error) -> bool {
    error.chain().any(|source| source.is::<std::io::Error>())
}

async fn bounded<T>(future: impl std::future::Future<Output = T>) -> Result<T> {
    bounded_for(COMMAND_TIMEOUT, future).await
}

async fn bounded_for<T>(timeout: Duration, future: impl std::future::Future<Output = T>) -> Result<T> {
    race(async { Ok(future.await) }, async {
        Timer::after(timeout).await;
        Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "fuzukue-server did not respond in time",
        )
        .into())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use smol::net::TcpListener;

    #[test]
    fn writing_requests_cannot_cross_an_unnegotiated_connection() {
        let mut connection = Connection {
            stream: BufReader::new(Box::new(smol::io::Cursor::new(Vec::<u8>::new()))),
            peer: None,
            enrolled: false,
            timing: None,
        };
        let citations = Request::CheckCitations { document: "root".into() };
        let locate = Request::LocatePdf {
            document: "pdf".into(),
            manuscript: None,
            pdf_revision: fuzukue_server_protocol::PdfRevision::from_build(b"pdf", b"sync"),
            page: 0,
            x: 0.5_f32.try_into().unwrap(),
            y: 0.75_f32.try_into().unwrap(),
        };
        let mut buffer = Vec::new();
        assert!(connection.append_request(&mut buffer, &citations).is_err());
        assert!(connection.append_request(&mut buffer, &locate).is_err());
        assert!(buffer.is_empty());
        let literature = Request::ListCitationLiterature {
            document: "root".into(), key: "k".into(), bib_file: "book.bib".into(), offset: 0,
        };
        let peer = Hello::local(&[]).with_writing();
        for (capability, accepted, rejected) in [
            (negotiation::CITATION_LITERATURE, &literature, &citations),
            (negotiation::CITATIONS, &citations, &literature),
            (negotiation::CITATIONS, &citations, &locate),
            (negotiation::SYNCTEX_NAVIGATION, &locate, &citations),
        ] {
            connection.peer = peer.negotiate(&Hello::local(&[capability]));
            buffer.clear();
            assert!(connection.append_request(&mut buffer, rejected).is_err());
            connection.append_request(&mut buffer, accepted).unwrap();
            assert_eq!(buffer, format!("{}\n", serde_json::to_string(accepted).unwrap()).as_bytes());
        }
    }

    #[test]
    fn large_writes_require_negotiation_and_complete_bounded_frames() {
        use fuzukue_server_protocol::{DOCUMENT_FRAME_BYTES, MAX_DOCUMENT_BYTES};
        let mut connection = Connection {
            stream: BufReader::new(Box::new(smol::io::Cursor::new(Vec::<u8>::new()))),
            peer: None, enrolled: false, timing: None,
        };
        let request = Request::WriteDocument {
            document_id: "id".into(), operation_id: "save".into(),
            expected_revision: "a".repeat(64), text: "\x01".repeat(MAX_DOCUMENT_BYTES),
        };
        let mut batch = Vec::new();
        assert!(connection.append_request(&mut batch, &request).is_err());
        assert!(batch.is_empty());
        let offer = Hello::local(&[]).with_writing();
        connection.peer = offer.negotiate(&offer);
        connection.append_request(&mut batch, &request).unwrap();
        let sent = batch.len();
        assert!(sent <= DOCUMENT_FRAME_BYTES);
        let oversized = Request::ReadDocument { document_id: "x".repeat(DOCUMENT_FRAME_BYTES) };
        assert!(connection.append_request(&mut batch, &oversized).is_err());
        assert_eq!(batch.len(), sent);
        for suffix in ["".to_owned(), " ".repeat(DOCUMENT_FRAME_BYTES) + "\n"] {
            let line = r#"{"type":"error","code":"a","message":"b"}"#.to_owned() + &suffix;
            connection.stream = BufReader::new(Box::new(smol::io::Cursor::new(line.into_bytes())));
            assert!(smol::block_on(connection.receive_document()).is_err());
        }
    }

    #[test]
    fn followup_commands_require_explicit_peer_support() {
        let offer = Hello::local(&[negotiation::CHAT_FOLLOWUPS]);
        let mut connection = Connection {
            stream: BufReader::new(Box::new(smol::io::Cursor::new(Vec::<u8>::new()))),
            peer: offer.negotiate(&Hello::local(&[negotiation::DESK_ACTIVITY])),
            enrolled: false,
            timing: None,
        };
        let request = Request::ChangeFollowup {
            thread_id: "chat".into(), turn_cursor: 1, id: "first".into(),
            change: fuzukue_server_protocol::FollowupChange::Cancel { revision: 1 },
        };
        let mut buffer = Vec::new();
        assert!(connection.append_request(&mut buffer, &request).is_err());
        assert!(buffer.is_empty());
        connection.peer = offer.negotiate(&offer);
        connection.append_request(&mut buffer, &request).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&buffer).unwrap()["op"], "change_followup");
    }

    #[test]
    fn previous_server_accepts_the_real_client_after_hello_probe() {
        smol::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let old_server = async {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                let probe: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(probe["op"], "hello");
                socket.get_mut().write_all(
                    b"{\"type\":\"error\",\"code\":\"invalid_request\",\"message\":\"Invalid protocol request\"}\n",
                ).await.unwrap();
                line.clear();
                socket.read_line(&mut line).await.unwrap();
                assert_eq!(line, "{\"op\":\"list_threads\"}\n");
                socket
                    .get_mut()
                    .write_all(b"{\"type\":\"threads\",\"threads\":[]}\n")
                    .await
                    .unwrap();
            };
            let new_client = async {
                let mut connection = Connection::open(address, &Request::ListThreads)
                    .await
                    .unwrap();
                assert!(connection.supports(negotiation::DURABLE_REPLAY).is_none());
                assert!(matches!(
                    connection.bounded_receive().await.unwrap(),
                    Response::Threads { threads } if threads.is_empty()
                ));
            };
            bounded(smol::future::zip(old_server, new_client))
                .await
                .unwrap();
        });
    }
}
