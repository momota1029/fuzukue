//! A persistent connection carries one ordered stream of bounded frames.
//! The sender never retries a mutation on an ambiguous disconnect.
mod pdf;
use crate::{Reply, Request};
use anyhow::{bail, ensure, Result};
pub use pdf::{read_request, write_reply, Pdf, TexZip};
use rustls::{
    client::ClientConnection,
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
    server::{ServerConnection, WebPkiClientVerifier},
    ClientConfig, RootCertStore, ServerConfig, StreamOwned,
};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

const LIMIT: usize = 32 * 1024 * 1024;
const REPLY_TIMEOUT: Duration = Duration::from_secs(45);
const BOOK_TIMEOUT: Duration = Duration::from_secs(600);
const ID: &str = "fuzukue.local";
pub trait Channel: Read + Write + Send {}
impl<T: Read + Write + Send> Channel for T {}
pub type Pipe = Box<dyn Channel>;

pub fn read<T: DeserializeOwned>(io: &mut Pipe) -> Result<T> {
    let mut length = [0; 4];
    io.read_exact(&mut length)?;
    read_frame(io, length)
}

/// A hidden desk can be silent indefinitely. Only wait between complete
/// requests. The first request, partial frames and replies keep their deadlines.
pub fn next_request(io: &mut Pipe) -> Result<Request> {
    let mut length = [0; 4];
    loop {
        match io.read_exact(&mut length[..1]) {
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue
            }
            result => {
                result?;
                break;
            }
        }
    }
    io.read_exact(&mut length[1..])?;
    let header = read_frame(io, length)?;
    pdf::request_body(io, header)
}

fn read_frame<T: DeserializeOwned>(io: &mut Pipe, length: [u8; 4]) -> Result<T> {
    let n = u32::from_be_bytes(length) as usize;
    ensure!((1..=LIMIT).contains(&n), "frame size out of range");
    let mut data = vec![0; n];
    io.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}
pub fn write(io: &mut Pipe, msg: &impl Serialize) -> Result<()> {
    let data = serde_json::to_vec(msg)?;
    ensure!(data.len() <= LIMIT, "frame too large");
    io.write_all(&(data.len() as u32).to_be_bytes())?;
    io.write_all(&data)?;
    io.flush()?;
    Ok(())
}

fn identity(
    dir: &Path,
) -> Result<(
    RootCertStore,
    Vec<CertificateDer<'static>>,
    PrivateKeyDer<'static>,
)> {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(dir.join("ca.pem"))?)?;
    Ok((
        roots,
        vec![CertificateDer::from_pem_file(dir.join("cert.pem"))?],
        PrivateKeyDer::from_pem_file(dir.join("key.pem"))?,
    ))
}
fn setup(t: &TcpStream, read_timeout: Duration) -> Result<()> {
    t.set_nodelay(true)?;
    t.set_read_timeout(Some(read_timeout))?;
    t.set_write_timeout(Some(Duration::from_secs(15)))?;
    Ok(())
}
#[derive(Clone)]
pub struct Listener(Option<Arc<ServerConfig>>);
impl Listener {
    pub fn new(addr: SocketAddr, dir: Option<&Path>) -> Result<Self> {
        if let Some(dir) = dir {
            let (roots, cert, key) = identity(dir)?;
            let verifier = WebPkiClientVerifier::builder_with_provider(
                Arc::new(roots),
                Arc::new(rustls::crypto::ring::default_provider()),
            )
            .build()?;
            let cfg = ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()?
            .with_client_cert_verifier(verifier)
            .with_single_cert(cert, key)?;
            return Ok(Self(Some(Arc::new(cfg))));
        }
        ensure!(addr.ip().is_loopback(), "use --tls DIR for remote clients");
        Ok(Self(None))
    }
    pub fn accept(&self, t: TcpStream) -> Result<Pipe> {
        setup(&t, REPLY_TIMEOUT)?;
        Ok(match &self.0 {
            Some(cfg) => Box::new(StreamOwned::new(ServerConnection::new(cfg.clone())?, t)),
            None => Box::new(t),
        })
    }
}

#[derive(Clone)]
pub struct Endpoint {
    addr: SocketAddr,
    tls: Option<Arc<ClientConfig>>,
    manage_workspaces: Arc<AtomicBool>,
}
impl Endpoint {
    pub fn address(&self) -> SocketAddr {
        self.addr
    }
    pub fn new(addr: SocketAddr, dir: Option<&Path>) -> Result<Self> {
        let tls = if let Some(dir) = dir {
            let (roots, cert, key) = identity(dir)?;
            Some(Arc::new(
                ClientConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_safe_default_protocol_versions()?
                .with_root_certificates(roots)
                .with_client_auth_cert(cert, key)?,
            ))
        } else {
            ensure!(addr.ip().is_loopback(), "use --tls DIR for remote servers");
            None
        };
        Ok(Self {
            addr,
            tls,
            manage_workspaces: Default::default(),
        })
    }
    // UI hint shared by clones of this endpoint, never an authorization token.
    pub fn manages_workspaces(&self) -> bool {
        self.tls.is_some() && self.manage_workspaces.load(Ordering::Relaxed)
    }
    pub fn connection(&self) -> Remote {
        Remote {
            endpoint: self.clone(),
            pipe: None,
            timeout: REPLY_TIMEOUT,
        }
    }
    /// A dedicated background connection for a book import or export.
    /// Ordinary editing and chat use a separate connection.
    pub fn book_connection(&self) -> Remote {
        Remote {
            timeout: BOOK_TIMEOUT,
            ..self.connection()
        }
    }
    pub fn connect(&self) -> Result<Pipe> {
        self.connect_for(REPLY_TIMEOUT)
    }
    fn connect_for(&self, timeout: Duration) -> Result<Pipe> {
        let t = TcpStream::connect_timeout(&self.addr, Duration::from_secs(4))?;
        setup(&t, timeout)?;
        Ok(match &self.tls {
            Some(cfg) => Box::new(StreamOwned::new(
                ClientConnection::new(cfg.clone(), ID.try_into()?)?,
                t,
            )),
            None => Box::new(t),
        })
    }
}
pub struct Remote {
    endpoint: Endpoint,
    pipe: Option<Pipe>,
    timeout: Duration,
}
impl Remote {
    /// Configure the renderer's dedicated connection before requesting a
    /// view. Leave time for the frame and transport after building the book.
    /// Drop the previous socket only if its read deadline has changed.
    pub fn prepare_preview(&mut self, source_bytes: usize) {
        let build = crate::layout::preview_timeout(source_bytes);
        let deadline = if build <= REPLY_TIMEOUT {
            REPLY_TIMEOUT
        } else {
            build + REPLY_TIMEOUT
        };
        if self.timeout != deadline {
            self.pipe = None;
            self.timeout = deadline;
        }
    }

    pub fn call(&mut self, req: Request) -> Result<Reply> {
        self.call_with_history(req, false)
    }

    /// The chat view can retain a matching prefix while the last turn
    /// streams. All other callers receive a fully assembled snapshot.
    pub fn poll_chat(
        &mut self,
        file: String,
        app_id: String,
        known: crate::Known,
    ) -> Result<Reply> {
        self.call_with_history(
            Request::Sync {
                file,
                app_id,
                known,
            },
            true,
        )
    }

    fn call_with_history(&mut self, req: Request, reuse: bool) -> Result<Reply> {
        let mut reply = self.exchange(&req)?;
        if let (
            Request::Sync {
                file,
                app_id,
                known,
            },
            Reply::Snapshot(s),
        ) = (&req, &mut reply)
        {
            if s.earlier != 0
                && !(reuse && !known.history.is_empty() && known.history == s.known.history)
            {
                let mut pages = Vec::new();
                let mut before = s.earlier;
                while before != 0 {
                    let Reply::ChatHistory { turns } = self.exchange(&Request::ChatHistory {
                        file: file.clone(),
                        app_id: app_id.clone(),
                        before,
                        revision: s.known.history.clone(),
                    })?
                    else {
                        bail!("Missing conversation page")
                    };
                    ensure!(
                        !turns.is_empty() && turns.len() <= before,
                        "Invalid conversation page"
                    );
                    before -= turns.len();
                    pages.push(turns);
                }
                let mut history: Vec<_> = pages.into_iter().rev().flatten().collect();
                ensure!(
                    crate::stamp(serde_json::to_vec(&history)?) == s.known.history,
                    "Conversation changed during sync"
                );
                history.extend(
                    s.chat
                        .take()
                        .ok_or_else(|| anyhow::anyhow!("Missing latest turn"))?,
                );
                s.chat = Some(history);
                s.earlier = 0;
            }
        }
        Ok(reply)
    }

    fn exchange(&mut self, req: &Request) -> Result<Reply> {
        let retry = self.pipe.is_some()
            && matches!(
                req,
                Request::Sync { .. }
                    | Request::ChatHistory { .. }
                    | Request::View { .. }
                    | Request::Image { .. }
                    | Request::Proposal { .. }
                    | Request::List
                    | Request::MemorySpace
                    | Request::MemoryIds
                    | Request::MemoryExport { .. }
            );
        let operation = |p: &mut Pipe| pdf::exchange(p, req);
        let mut p = match self.pipe.take() {
            Some(p) => p,
            None => self.endpoint.connect_for(self.timeout)?,
        };
        let reply = match operation(&mut p) {
            Err(e) if retry && e.downcast_ref::<std::io::Error>().is_some() => {
                p = self.endpoint.connect_for(self.timeout)?;
                operation(&mut p)?
            }
            other => other?,
        };
        if let Reply::Files {
            manage_workspaces, ..
        } = &reply
        {
            self.endpoint
                .manage_workspaces
                .store(*manage_workspaces, Ordering::Relaxed);
        }
        self.pipe = Some(p);
        if let Reply::Error { message } = reply {
            bail!("{message}")
        }
        Ok(reply)
    }
}

#[test]
fn large_previews_keep_a_dedicated_connection_until_the_deadline_changes() -> Result<()> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let endpoint = Endpoint::new(listener.local_addr()?, None)?;
    let mut preview = endpoint.connection();
    preview.prepare_preview(2 << 20);
    assert!(preview.timeout > BOOK_TIMEOUT);
    preview.pipe = Some(Box::new(TcpStream::connect(endpoint.address())?));
    preview.prepare_preview((2 << 20) + 1);
    assert!(preview.pipe.is_some());
    preview.prepare_preview(512 << 10);
    assert!(preview.pipe.is_none());
    assert!(preview.timeout > Duration::from_secs(180));
    assert_eq!(endpoint.connection().timeout, REPLY_TIMEOUT);
    preview.prepare_preview(8);
    assert_eq!(preview.timeout, REPLY_TIMEOUT);
    Ok(())
}

#[test]
fn book_replies_have_a_separate_deadline_on_the_client_only() -> Result<()> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let endpoint = Endpoint::new(listener.local_addr()?, None)?;
    let client = TcpStream::connect(endpoint.address())?;
    let (server, _) = listener.accept()?;
    setup(&server, REPLY_TIMEOUT)?;
    setup(&client, endpoint.book_connection().timeout)?;
    assert_eq!(client.read_timeout()?, Some(Duration::from_secs(600)));
    assert_eq!(server.read_timeout()?, Some(Duration::from_secs(45)));
    setup(&client, endpoint.connection().timeout)?;
    assert_eq!(client.read_timeout()?, server.read_timeout()?);
    assert_eq!(client.write_timeout()?, Some(Duration::from_secs(15)));
    Ok(())
}
