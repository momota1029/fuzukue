use anyhow::{Context, Result};
use fuzukue_server_protocol::update::operator::{self, Request, State};
use std::{
    fs::{self, OpenOptions},
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::RwLock,
    task::JoinSet,
    time::{sleep, timeout},
};

#[derive(Clone)]
pub(super) struct Operator {
    root: PathBuf,
    address: Option<SocketAddr>,
    native: bool,
}

impl Operator {
    pub(super) fn local(root: PathBuf) -> Self {
        Self { root, address: None, native: true }
    }

    pub(super) fn configured() -> Result<Option<Self>> {
        let Some(root) = std::env::var_os("FUZUKUE_DOGFOOD_OPERATOR_ROOT") else {
            return Ok(None);
        };
        let root = PathBuf::from(root);
        anyhow::ensure!(
            root.is_absolute(),
            "The Dogfood operator root must be absolute"
        );
        let address: Option<SocketAddr> = std::env::var("FUZUKUE_DOGFOOD_OPERATOR_ADDRESS")
            .ok().map(|address| address.parse()).transpose()?;
        if let Some(address) = address {
            anyhow::ensure!(
                address.port() != 0
                    && (address.ip().is_loopback() || operator::is_tailscale(address.ip())),
                "The Dogfood operator needs a loopback or Tailscale address with a fixed port"
            );
        }
        Ok(Some(Self { root, address, native: false }))
    }

    pub(super) fn pending(&self) -> bool {
        self.root.join(operator::REQUEST_FILE).is_file()
    }

    pub(super) fn apply(&self, sequence: u64) -> Result<State> {
        use std::io::Write as _;
        anyhow::ensure!(!self.root.join(operator::STARTUP_FILE).is_file(),
            "The managed installation is already restarting");
        let install = if self.native {
            Some(self.root.clone())
        } else {
            std::env::var_os("FUZUKUE_UPDATE_INSTALL").map(PathBuf::from)
        };
        if let Some(install) = install {
            let installed = toryo_core::update_channel::status(&install)?;
            if installed.sequence == sequence {
                use fuzukue_server_protocol::update::Phase;
                anyhow::ensure!(matches!(installed.phase, Phase::Ready | Phase::Busy),
                    "The selected release was reverted or could not be started");
                return Ok(State::Completed);
            }
            anyhow::ensure!(installed.sequence < sequence, "The selected release is older than the installation");
        }
        let path = self.root.join(operator::REQUEST_FILE);
        let mut request = tempfile::NamedTempFile::new_in(&self.root)?;
        write!(request, "{sequence}")?;
        request.as_file().sync_all()?;
        match request.persist_noclobber(&path) {
            Ok(_) => Ok(State::WaitingForIdle),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists
                && fs::read_to_string(path)?.parse().ok() == Some(sequence) => Ok(State::WaitingForIdle),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn request(&self, request: Request) -> Result<State> {
        if matches!(request, Request::ApplyUpdate) {
            let path = self.root.join(operator::REQUEST_FILE);
            match OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(file) => file.sync_all()?,
                Err(error) if error.kind() == ErrorKind::AlreadyExists && self.pending() => {}
                Err(error) => return Err(error.into()),
            }
            return Ok(State::WaitingForIdle);
        }
        if self.pending() || self.root.join(operator::STARTUP_FILE).is_file() {
            return Ok(State::WaitingForIdle);
        }
        match fs::read(self.root.join(operator::RESULT_FILE)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == ErrorKind::NotFound && self.native => {
                use toryo_core::update_channel::handoff::{JournalStore, Phase};
                Ok(match JournalStore::open(&self.root)?.read()?.map(|journal| journal.phase) {
                    Some(Phase::Committed) => State::Completed,
                    Some(Phase::RolledBack | Phase::Aborted) => State::Failed,
                    Some(_) => State::WaitingForIdle,
                    None => State::Idle,
                })
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(State::Idle),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) async fn serve(self, requests: Arc<RwLock<bool>>) {
        let Some(address) = self.address else { return };
        let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, address.port()));
        if address == loopback {
            self.listen(loopback, &requests).await;
        } else {
            tokio::join!(
                self.listen(loopback, &requests),
                self.listen(address, &requests)
            );
        }
    }

    async fn listen(&self, address: SocketAddr, requests: &Arc<RwLock<bool>>) {
        loop {
            match TcpListener::bind(address).await {
                Ok(listener) => {
                    eprintln!("Dogfood operator listening on {address}");
                    if let Err(error) = self.accept(listener, requests).await {
                        eprintln!("Dogfood operator at {address}: {error:#}");
                    }
                }
                Err(error) => eprintln!("Dogfood operator could not bind {address}: {error}"),
            }
            // The Tailscale interface may appear after the user logs in.
            sleep(Duration::from_secs(5)).await;
        }
    }

    async fn accept(&self, listener: TcpListener, requests: &Arc<RwLock<bool>>) -> Result<()> {
        let local = listener.local_addr()?.ip();
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, peer) = accepted?;
                    if operator::permits(local, peer.ip()) && connections.len() < 16 {
                        let operator = self.clone();
                        let requests = Arc::clone(requests);
                        connections.spawn(async move {
                            if let Ok(Err(error)) = timeout(Duration::from_secs(3), operator.handle(stream, &requests)).await {
                                eprintln!("Dogfood operator request: {error:#}");
                            }
                        });
                    }
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    }

    async fn handle(&self, stream: TcpStream, requests: &RwLock<bool>) -> Result<()> {
        let (input, mut output) = stream.into_split();
        let mut frame = Vec::new();
        BufReader::new(input)
            .take(operator::MAX_FRAME)
            .read_until(b'\n', &mut frame)
            .await?;
        anyhow::ensure!(
            frame.ends_with(b"\n"),
            "Incomplete Dogfood operator request"
        );
        let request = serde_json::from_slice(&frame).context("Invalid Dogfood operator request")?;
        // Keep the idle transition behind the acknowledgment of an accepted request.
        let stopping = requests.read().await;
        if *stopping {
            return Ok(());
        }
        let state = self.request(request).unwrap_or_else(|error| {
            eprintln!("Dogfood operator could not record or read an update: {error:#}");
            State::Failed
        });
        let mut reply = serde_json::to_vec(&state)?;
        reply.push(b'\n');
        output.write_all(&reply).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_address_scope() {
        let permitted = |local: &str, peer: &str| {
            operator::permits(local.parse().unwrap(), peer.parse().unwrap())
        };
        assert!(permitted("127.0.0.1", "127.0.0.1"));
        assert!(permitted("100.64.0.1", "100.127.255.255"));
        assert!(permitted("fd7a:115c:a1e0::1", "fd7a:115c:a1e0::2"));
        for (local, peer) in [
            ("0.0.0.0", "100.64.0.1"),
            ("127.0.0.1", "100.64.0.1"),
            ("100.64.0.1", "127.0.0.1"),
            ("100.64.0.1", "100.128.0.1"),
            ("100.64.0.1", "100.63.255.255"),
            ("100.64.0.1", "192.168.0.1"),
            ("fd7a:115c:a1e0::1", "fd7a:115c:a1e1::1"),
        ] {
            assert!(!permitted(local, peer));
        }
    }

    #[tokio::test]
    async fn operator_accepts_one_pending_update_and_exposes_its_result() -> Result<()> {
        let root = tempfile::tempdir()?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let operator = Operator {
            root: root.path().into(),
            address: Some(address),
            native: false,
        };
        let handler = operator.clone();
        let requests = Arc::new(RwLock::new(false));
        let accepting = tokio::spawn(async move { handler.accept(listener, &requests).await });
        async fn call(address: SocketAddr, request: Request) -> Result<State> {
            let mut stream = TcpStream::connect(address).await?;
            let mut bytes = serde_json::to_vec(&request)?;
            bytes.push(b'\n');
            stream.write_all(&bytes).await?;
            let mut reply = String::new();
            BufReader::new(stream).read_line(&mut reply).await?;
            Ok(serde_json::from_str(&reply)?)
        }
        assert_eq!(call(address, Request::UpdateStatus).await?, State::Idle);
        let (first, second) = tokio::join!(
            call(address, Request::ApplyUpdate),
            call(address, Request::ApplyUpdate)
        );
        assert_eq!(first?, State::WaitingForIdle);
        assert_eq!(second?, State::WaitingForIdle);
        assert!(operator.pending());
        fs::write(
            root.path().join(operator::RESULT_FILE),
            serde_json::to_vec(&State::Busy)?,
        )?;
        assert_eq!(
            call(address, Request::UpdateStatus).await?,
            State::WaitingForIdle
        );
        fs::remove_file(root.path().join(operator::REQUEST_FILE))?;
        assert_eq!(call(address, Request::UpdateStatus).await?, State::Busy);
        accepting.abort();
        Ok(())
    }
}
