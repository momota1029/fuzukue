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
            #[cfg(all(test, unix))]
            if let Some(stream) = socket_fixture::connect(address)? {
                return Ok(stream);
            }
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
            negotiation::ROLE_MODEL_SETTINGS,
            negotiation::ROLE_MODEL_STREAM,
            negotiation::CHAT_DEFAULTS, negotiation::TORYO_WORKSPACE_SLOTS,
            negotiation::REGENERATE_REPLY,
            negotiation::CONVERSATION_ALERTS,
            negotiation::CHAT_TITLE_UPDATES,
            negotiation::THREAD_HISTORY_PAGES,
            negotiation::FILE_STREAM,
            negotiation::CREATE_FILE_PROTOCOL,
            negotiation::TAB_WORK_EVENTS,
            negotiation::DESK_REPLY_PREVIEW,
            negotiation::BATCH_WORK_ACTIONS,
            negotiation::CHAT_FOLLOWUPS,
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
        bounded(self.receive()).await?
    }

    pub(crate) async fn bounded_receive(&mut self) -> Result<Response> {
        bounded(self.receive()).await?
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
        if matches!(request, Request::ApproveBatch { .. } | Request::RetryIntegrationBatch { .. })
            && self.supports(negotiation::BATCH_WORK_ACTIONS) != Some(true)
        {
            anyhow::bail!("Server update required for batch work actions");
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

    pub(crate) async fn receive(&mut self) -> Result<Response> {
        let mut line = String::new();
        if self.stream.read_line(&mut line).await? == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "fuzukue-server closed the connection",
            )
            .into());
        }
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

#[cfg(all(test, unix))]
pub(crate) mod socket_fixture {
    use super::*;
    use std::{cell::RefCell, os::unix::net::UnixStream};

    type Accept = Box<dyn Fn(smol::Async<UnixStream>)>;
    thread_local! {
        static FIXTURE: RefCell<Option<(SocketAddr, Accept)>> = const { RefCell::new(None) };
    }

    pub(crate) fn run<T>(
        address: SocketAddr,
        accept: impl Fn(smol::Async<UnixStream>) + 'static,
        test: impl FnOnce() -> T,
    ) -> T {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FIXTURE.with(|fixture| fixture.replace(None));
            }
        }
        assert!(FIXTURE.with(|fixture| fixture.replace(Some((address, Box::new(accept)))).is_none()));
        let _reset = Reset;
        test()
    }

    pub(super) fn connect(address: SocketAddr) -> Result<Option<Box<dyn WireStream>>> {
        FIXTURE.with(|fixture| {
            let fixture = fixture.borrow();
            let Some((bound, accept)) = fixture.as_ref() else { return Ok(None) };
            if *bound != address {
                return Ok(None);
            }
            let (client, server) = UnixStream::pair()?;
            accept(smol::Async::new(server)?);
            let stream: Box<dyn WireStream> = Box::new(smol::Async::new(client)?);
            Ok(Some(stream))
        })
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
