use std::{
    collections::{HashMap, VecDeque},
    ffi::OsString,
    fs,
    io::{Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use fuzukue_server_protocol::{
    enrollment::{
        self, read_frame, storage, tailscale, tls, write_frame, Approval, Authentication, Delivery,
        Id, Key, Offer, Peer, Receipt, Settings, CLIENT_EXE, DELIVERY_TIMEOUT, IO_TIMEOUT,
    },
    signed_update::WINDOWS_X64,
};
use ring::{rand::SystemRandom, signature::Ed25519KeyPair};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt},
    net::{TcpSocket, TcpStream},
    time::{interval, sleep, timeout},
};
use tokio_rustls::{server::TlsStream, TlsAcceptor};
use toryo_core::update_channel::ClientRelease;
use zeroize::Zeroizing;

use crate::enrollment_transfer::{copy_executable, finish_package, package_digest, write_file};

#[cfg(all(feature = "dev-relay", any(windows, test)))]
pub mod dev;

const SERVER_FILE: &str = "server.json";
const TLS_KEY: &str = "tls-key.bin";
const OFFER: &str = "offer.json";
const APPROVAL: &str = "approval.json";
const STAGED_KEY: &str = "pending-key.bin";
const ACTIVE_LIMIT: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Serialize, Deserialize)]
struct Host {
    node: String,
    endpoint: SocketAddr,
}

#[derive(Clone)]
struct Registry(PathBuf);

#[derive(Debug)]
struct Device {
    settings: Settings,
    peer: Peer,
    receiver: SocketAddr,
    acknowledged: bool,
    proved: bool,
    revoked: bool,
}

impl Registry {
    fn initialize(&self) -> Result<()> {
        let db = Connection::open(self.0.join("devices.sqlite"))?;
        db.execute_batch(
            "BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS devices (
                id BLOB PRIMARY KEY, generation INTEGER NOT NULL UNIQUE,
                node TEXT NOT NULL, login TEXT NOT NULL, settings TEXT NOT NULL,
                receiver TEXT NOT NULL, created INTEGER NOT NULL,
                acknowledged INTEGER NOT NULL DEFAULT 0, proved INTEGER NOT NULL DEFAULT 0,
                revoked INTEGER NOT NULL DEFAULT 0
            );
            CREATE UNIQUE INDEX IF NOT EXISTS live_receiver ON devices(node, receiver) WHERE revoked = 0;
            DROP INDEX IF EXISTS live_node;
            COMMIT;",
        )?;
        Ok(())
    }

    fn open(&self) -> Result<Connection> {
        let db = Connection::open_with_flags(
            self.0.join("devices.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        db.busy_timeout(Duration::from_millis(500))?;
        Ok(db)
    }

    fn find(&self, id: Id) -> Result<Option<Device>> {
        let db = self.open()?;
        let row = db.query_row(
            "SELECT settings,node,login,receiver,acknowledged,proved,revoked FROM devices WHERE id = ?1",
            [&id[..]], |row| Ok((
                row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?,
                row.get::<_, String>(3)?, row.get(4)?, row.get(5)?, row.get(6)?,
            )),
        ).optional()?;
        row.map(
            |(settings, node, login, receiver, acknowledged, proved, revoked)| {
                Ok(Device {
                    settings: serde_json::from_str(&settings)?,
                    peer: Peer { node, login },
                    receiver: receiver.parse()?,
                    acknowledged,
                    proved,
                    revoked,
                })
            },
        )
        .transpose()
    }

    fn staging(&self, id: Id) -> PathBuf {
        self.0.join(id_string(id))
    }

    fn update(&self, id: Id, query: &str) -> Result<bool> {
        Ok(self.open()?.execute(query, [&id[..]])? == 1)
    }

    fn acknowledge(&self, id: Id) -> Result<()> {
        ensure!(
            self.update(
                id,
                "UPDATE devices SET acknowledged = 1 WHERE id = ?1 AND revoked = 0"
            )?,
            "Enrollment was revoked"
        );
        self.cleanup(id)
    }

    fn proved(&self, id: Id) -> Result<bool> {
        if !self.update(
            id,
            "UPDATE devices SET proved = 1 WHERE id = ?1 AND revoked = 0",
        )? {
            return Ok(false);
        }
        // The proof commits even if Windows briefly has a staging file open.
        self.cleanup(id)?;
        Ok(true)
    }

    fn is_active(&self, id: Id) -> Result<bool> {
        Ok(self
            .open()?
            .query_row(
                "SELECT NOT revoked FROM devices WHERE id = ?1",
                [&id[..]],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    fn cleanup(&self, id: Id) -> Result<()> {
        if self
            .find(id)?
            .is_some_and(|row| row.revoked || (row.acknowledged && row.proved))
        {
            match fs::remove_dir_all(self.staging(id)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                other => other?,
            }
        }
        Ok(())
    }

    fn sweep(&self) -> Result<()> {
        let db = self.open()?;
        let mut query =
            db.prepare("SELECT id FROM devices WHERE revoked OR (acknowledged AND proved)")?;
        let ids = query.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
        for id in ids {
            let id = id?
                .try_into()
                .map_err(|_| anyhow::anyhow!("Invalid registered key ID"))?;
            self.cleanup(id)?;
        }
        Ok(())
    }
}

pub(crate) struct RemoteAuth {
    local: SocketAddr,
    registry: Registry,
    acceptor: TlsAcceptor,
    pin: Key,
    node: String,
    attempts: Mutex<HashMap<Id, VecDeque<Instant>>>,
    #[cfg(all(feature = "dev-relay", any(windows, test)))]
    dev_device: Option<crate::dev_handoff::Identity>,
    #[cfg(test)]
    test_transport: Option<(SocketAddr, HashMap<SocketAddr, Peer>)>,
}

impl RemoteAuth {
    pub(crate) async fn load(root: PathBuf, address: SocketAddr) -> Result<Self> {
        ensure!(root.is_absolute(), "Use an absolute enrollment root");
        let host = load_host(&root)?;
        ensure!(
            host.endpoint == address,
            "Enrollment endpoint does not match the Tailscale listener"
        );
        tailscale::check_local(address, &host.node).await?;
        let private = storage::unprotect(
            &storage::read_small(&root.join(TLS_KEY), 8192)?,
            host.node.as_bytes(),
        )?;
        let (config, pin) = tls::server(&private)?;
        let registry = Registry(root);
        registry.open()?;
        registry.sweep()?;
        Ok(Self {
            local: address,
            registry,
            acceptor: TlsAcceptor::from(config),
            pin,
            node: host.node,
            attempts: Mutex::new(HashMap::new()),
            #[cfg(all(feature = "dev-relay", any(windows, test)))]
            dev_device: None,
            #[cfg(test)]
            test_transport: None,
        })
    }

    fn listener_address(&self) -> SocketAddr {
        #[cfg(test)]
        if let Some((address, _)) = &self.test_transport {
            return *address;
        }
        self.local
    }

    async fn identify(&self, address: SocketAddr) -> Result<Peer> {
        #[cfg(test)]
        if let Some((_, peers)) = &self.test_transport {
            return peers.get(&address).cloned().context("Unknown test peer");
        }
        #[cfg(all(feature = "dev-relay", any(windows, test)))]
        if self.dev_device.is_some() {
            return dev::retry_identity(None, || tailscale::authenticate(address)).await;
        }
        tailscale::authenticate(address).await
    }

    pub(crate) async fn authenticate(
        &self,
        socket: TcpStream,
    ) -> Result<(TlsStream<TcpStream>, Id, Peer, SocketAddr)> {
        let address = socket.peer_addr()?;
        ensure!(
            socket.local_addr()? == self.listener_address(),
            "Wrong enrolled listener"
        );
        let peer = self.identify(address).await?;
        let (stream, id) = self
            .authenticate_peer(socket, &peer, async {
                Ok(self.identify(address).await? == peer)
            })
            .await?;
        Ok((stream, id, peer, address))
    }

    pub(crate) async fn authenticate_peer<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        socket: S,
        peer: &Peer,
        revalidate: impl std::future::Future<Output = Result<bool>>,
    ) -> Result<(TlsStream<S>, Id)> {
        let mut stream = self.acceptor.accept(socket).await?;
        let Authentication::Identify(id) = read_frame(&mut stream).await? else {
            bail!("Expected an enrollment key ID");
        };
        #[cfg(all(feature = "dev-relay", any(windows, test)))]
        if self.dev_device.is_some() {
            self.check(id)?;
        }
        let device = self.registry.find(id)?.filter(|device| {
            #[cfg(all(feature = "dev-relay", any(windows, test)))]
            if self.dev_device.as_ref().is_some_and(|expected| {
                expected.peer != device.peer || expected.settings != device.settings
            }) {
                return false;
            }
            !device.revoked
                && &device.peer == peer
                && device.settings.server_node == self.node
                && device.settings.endpoint == self.local
                && device.settings.tls_pin == self.pin
        });
        let Some(device) = device.filter(|_| self.allow_attempt(id)) else {
            write_frame(&mut stream, &Authentication::Denied).await?;
            bail!("Remote enrollment denied");
        };

        let nonce: Key = enrollment::random()?;
        let binding = tls::server_binding(stream.get_ref().1)?;
        write_frame(&mut stream, &Authentication::Challenge(nonce)).await?;
        // The nonce has one use, on this socket, within the enclosing authentication deadline.
        let proof = match read_frame(&mut stream).await? {
            Authentication::Proof(value) if value.len() == 88 => STANDARD.decode(value).ok(),
            _ => None,
        };
        let verified = proof.is_some_and(|proof| {
            enrollment::verify_proof(
                device.settings.client_public,
                &device.settings,
                nonce,
                binding,
                &proof,
            )
            .is_ok()
        });
        if !verified || !revalidate.await? || !self.registry.proved(id)? {
            write_frame(&mut stream, &Authentication::Denied).await?;
            bail!("Remote enrollment denied");
        }
        write_frame(&mut stream, &Authentication::Accepted).await?;
        Ok((stream, id))
    }

    fn allow_attempt(&self, id: Id) -> bool {
        let now = Instant::now();
        let mut attempts = self.attempts.lock().unwrap();
        attempts.retain(|_, history| {
            history
                .back()
                .is_some_and(|time| now.duration_since(*time) < Duration::from_secs(10))
        });
        let history = attempts.entry(id).or_default();
        history.retain(|time| now.duration_since(*time) < Duration::from_secs(10));
        if history.len() >= 120 {
            return false;
        }
        history.push_back(now);
        true
    }

    pub(crate) fn check(&self, id: Id) -> Result<()> {
        #[cfg(all(feature = "dev-relay", any(windows, test)))]
        if let Some(expected) = &self.dev_device {
            return self.check_dev(id, expected);
        }
        ensure!(
            self.registry.is_active(id)?,
            "Remote enrollment has been revoked"
        );
        Ok(())
    }

    pub(crate) async fn expires(&self, id: Id, peer: Peer, address: SocketAddr) -> Result<()> {
        let registry = async {
            let mut revocations = interval(Duration::from_millis(500));
            loop {
                revocations.tick().await;
                self.check(id)?;
            }
        };
        let identity = async {
            loop {
                sleep(Duration::from_secs(15)).await;
                ensure!(self.identify(address).await? == peer, "Remote peer identity changed");
            }
        };
        let check = async {
            tokio::select! {
                result = registry => result,
                result = identity => result,
            }
        };
        timeout(ACTIVE_LIMIT, check)
            .await
            .context("Remote enrollment session expired")?
    }
}

pub(crate) fn native_enrollment_root(install: &Path) -> PathBuf {
    let local = install.join("remote-enrollment");
    if local.join(SERVER_FILE).is_file() {
        return local;
    }
    std::env::var_os("FUZUKUE_REMOTE_ENROLLMENT").map_or(local, PathBuf::from)
}

pub(crate) fn configured_endpoint(root: &Path) -> Result<Option<SocketAddr>> {
    match fs::symlink_metadata(root.join(SERVER_FILE)) {
        Ok(_) => Ok(Some(load_host(root)?.endpoint)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn load_host(root: &Path) -> Result<Host> {
    let host: Host = serde_json::from_slice(&storage::read_small(&root.join(SERVER_FILE), 8192)?)?;
    enrollment::validate_node(&host.node)?;
    enrollment::endpoint(host.endpoint)?;
    Ok(host)
}

fn lock(root: &Path) -> Result<fs::File> {
    let file = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("management.lock"))?;
    file.try_lock()
        .context("Another enrollment management command is writing")?;
    Ok(file)
}

async fn initialize(root: PathBuf, host: Host) -> Result<()> {
    tailscale::check_local(host.endpoint, &host.node).await?;
    storage::private_root(&root)?;
    let _lock = lock(&root)?;
    ensure!(
        !root.join(SERVER_FILE).exists(),
        "Enrollment is already initialized"
    );
    if !root.join(TLS_KEY).exists() {
        let private = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| anyhow::anyhow!("Cannot generate the server TLS signing key"))?;
        let mut temporary = tempfile::NamedTempFile::new_in(&root)?;
        temporary.write_all(&storage::protect(private.as_ref(), host.node.as_bytes())?)?;
        temporary.as_file().sync_all()?;
        temporary.persist_noclobber(root.join(TLS_KEY))?;
    }
    let private = storage::unprotect(
        &storage::read_small(&root.join(TLS_KEY), 8192)?,
        host.node.as_bytes(),
    )?;
    tls::server(&private)?;
    Registry(root.clone()).initialize()?;
    let mut temporary = tempfile::NamedTempFile::new_in(&root)?;
    serde_json::to_writer(&mut temporary, &host)?;
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(root.join(SERVER_FILE))?;
    Ok(())
}

fn active_delivery(db: &Connection, peer: &Peer, receiver: SocketAddr) -> Result<Option<Id>> {
    let row: Option<(Id, String)> = db.query_row(
        "SELECT id,login FROM devices WHERE node = ?1 AND receiver = ?2 AND NOT revoked",
        params![peer.node, receiver.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?;
    match row {
        Some((id, login)) => {
            ensure!(login == peer.login, "Receiver belongs to a different Tailscale login");
            Ok(Some(id))
        }
        None => Ok(None),
    }
}

struct PackageSource {
    feed: PathBuf,
    update_key: PathBuf,
    channel: String,
    native_exe: Option<PathBuf>,
}

impl PackageSource {
    #[cfg(any(windows, test))]
    fn native(install: &Path, running_exe: &Path) -> Result<Self> {
        use fuzukue_server_protocol::update::FEED_SOURCE_FILE;
        use toryo_core::update_channel::{installed_feed, status};

        ensure!(install.is_absolute(), "Use an absolute native installation root");
        let state = status(install)?;
        let client = state.components.iter().find(|item| item.name == "client")
            .context("The native installation has no current client")?;
        let executable = install.join("versions").join(&client.current).join("client").join(CLIENT_EXE);
        ensure!(
            fs::canonicalize(&executable)? == fs::canonicalize(running_exe)?,
            "The running executable belongs to a different native installation"
        );
        let feed = match fs::read_to_string(install.join(FEED_SOURCE_FILE)) {
            Ok(source) => {
                ensure!(!source.is_empty(), "The selected native installation has an empty feed source");
                PathBuf::from(source)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                installed_feed(install, &state.channel)
            }
            Err(error) => return Err(error).context("Read the selected native installation's feed source"),
        };
        Ok(Self {
            feed,
            update_key: install.join("trusted-public-key"),
            channel: state.channel,
            native_exe: Some(executable),
        })
    }

    fn read(&self) -> Result<ClientRelease> {
        ClientRelease::read(&self.feed, &self.channel, &self.update_key)
            .with_context(|| format!("Read the signed {} release from {}", self.channel, self.feed.display()))
    }

    fn open_client(&self, signed: &ClientRelease) -> Result<(Box<dyn Read>, u64)> {
        match &self.native_exe {
            Some(path) => {
                let file = fs::File::open(path)?;
                let size = file.metadata()?.len();
                Ok((Box::new(file), size))
            }
            None => signed.open_client(WINDOWS_X64),
        }
    }
}

async fn register(
    root: PathBuf,
    peer: Peer,
    receiver: SocketAddr,
    source: &PackageSource,
    resume: bool,
) -> Result<Id> {
    peer.validate()?;
    enrollment::endpoint(receiver)?;
    ensure!(root.is_absolute(), "Use an absolute enrollment root");
    let _lock = lock(&root)?;
    let host = load_host(&root)?;
    let auth = RemoteAuth::load(root.clone(), host.endpoint).await?;
    ensure!(peer.node != host.node, "Enrollment requires two distinct nodes");
    if source.native_exe.is_some() {
        ensure!(
            tailscale::authenticate(receiver).await? == peer,
            "The receiver endpoint belongs to a different Tailscale node or login"
        );
    }
    let registry = auth.registry;
    registry.initialize()?;
    let db = registry.open()?;
    if let Some(id) = active_delivery(&db, &peer, receiver)? {
        ensure!(resume, "This device already has a live enrollment");
        let device = registry.find(id)?.context("Enrollment no longer exists")?;
        ensure!(
            device.peer == peer && device.receiver == receiver && !device.revoked,
            "Registered recipient differs from the requested node, login or address"
        );
        if !(device.acknowledged && device.proved) {
            let offer: Offer = serde_json::from_slice(&storage::read_small(
                &registry.staging(id).join(OFFER),
                3 * 1024 * 1024,
            )?)?;
            let signed = source.read()?;
            ensure!(
                offer.channel == source.channel
                    && offer.update_public.as_slice() == storage::read_small(&source.update_key, 32)?
                    && offer.signed_head == STANDARD.encode(signed.metadata.channel.as_bytes())
                    && offer.manifest == STANDARD.encode(signed.metadata.release.as_bytes()),
                "Pending enrollment is pinned to another signed package; use the original feed to retry"
            );
            if source.native_exe.is_some() {
                ensure!(
                    offer.settings.receiver == Some(receiver),
                    "Pending enrollment predates endpoint binding; revoke it before enrolling this window"
                );
            }
        }
        return Ok(id);
    }
    let generation: i64 = db.query_row(
        "SELECT COALESCE(MAX(generation), 0) + 1 FROM devices",
        [],
        |row| row.get(0),
    )?;
    let seed = Zeroizing::new(enrollment::random::<32>()?);
    let settings = Settings {
        delivery: enrollment::random()?,
        generation: generation.try_into()?,
        endpoint: host.endpoint,
        server_node: host.node,
        client_node: peer.node.clone(),
        tls_pin: auth.pin,
        client_public: enrollment::public(&enrollment::pair(&seed[..])?),
        // Explicit register/deliver also supports older standalone receivers.
        receiver: resume.then_some(receiver),
    };
    let signed = source.read()?;
    let offer = Offer {
        channel: source.channel.clone(),
        update_public: storage::read_small(&source.update_key, 32)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("Expected a raw Ed25519 public key"))?,
        signed_head: STANDARD.encode(signed.metadata.channel.as_bytes()),
        manifest: STANDARD.encode(signed.metadata.release.as_bytes()),
        settings,
    };
    let stage = tempfile::tempdir_in(&root)?;
    let digest = stage_client(source, &signed, &offer, stage.path()).await?;

    let id = offer.settings.delivery;
    let approval = Approval {
        delivery: id,
        sender_node: offer.settings.server_node.clone(),
        recipient_node: offer.settings.client_node.clone(),
        offer_hash: offer.digest()?,
        package_hash: finish_package(digest, &seed[..]),
    };
    write_file(
        &stage.path().join(APPROVAL),
        &serde_json::to_vec(&approval)?,
    )?;
    write_file(&stage.path().join(OFFER), &serde_json::to_vec(&offer)?)?;
    write_file(
        &stage.path().join(STAGED_KEY),
        &storage::protect(&seed[..], &id)?,
    )?;
    let final_path = registry.staging(id);
    ensure!(!final_path.exists(), "Enrollment key ID conflict");
    fs::rename(stage.path(), &final_path)?;
    let result = db.execute(
        "INSERT INTO devices(id,generation,node,login,settings,receiver,created) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![&id[..], generation, peer.node, peer.login, serde_json::to_string(&offer.settings)?,
            receiver.to_string(), i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?],
    );
    if result.is_err() {
        fs::remove_dir_all(&final_path)?;
    }
    result?;
    Ok(id)
}

async fn stage_client(
    source: &PackageSource,
    signed: &ClientRelease,
    offer: &Offer,
    stage: &Path,
) -> Result<sha2::Sha256> {
    let verified = offer.verify()?;
    let exe = stage.join(CLIENT_EXE);
    let (input, size) = source.open_client(signed)?;
    let mismatch = if source.native_exe.is_some() {
        "Selected native executable does not match the configured signed release"
    } else {
        "Feed artifact does not match the signed release"
    };
    ensure!(size == verified.artifact().size, "{mismatch}");
    let mut output = fs::File::options()
        .write(true)
        .create_new(true)
        .open(&exe)?;
    ensure!(
        std::io::copy(&mut input.take(size + 1), &mut output)? == size,
        "{mismatch}"
    );
    output.sync_all()?;
    drop(output);
    let mut input = tokio::fs::File::open(&exe).await?;
    let mut digest = package_digest(offer)?;
    copy_executable(
        &mut input,
        &mut tokio::io::sink(),
        verified.artifact(),
        &mut digest,
    )
    .await
    .context(mismatch)?;
    Ok(digest)
}

async fn delivery_socket(host: &Host, device: &Device) -> Result<TcpStream> {
    let socket = TcpSocket::new_v4()?;
    socket.bind(SocketAddr::new(host.endpoint.ip(), 0))?;
    let socket = timeout(IO_TIMEOUT, socket.connect(device.receiver)).await??;
    ensure!(
        socket.local_addr()?.ip() == host.endpoint.ip(),
        "Delivery used the wrong local socket"
    );
    ensure!(
        tailscale::authenticate(socket.peer_addr()?).await? == device.peer,
        "Delivery peer identity mismatch"
    );
    tailscale::check_local(host.endpoint, &host.node).await?;
    Ok(socket)
}

async fn send_once(
    host: &Host,
    registry: &Registry,
    device: &Device,
    offer: &Offer,
    approval: &Approval,
) -> Result<Receipt> {
    let mut authorization = delivery_socket(host, device).await?;
    ensure!(
        registry.is_active(offer.settings.delivery)?,
        "Enrollment was revoked"
    );
    write_frame(&mut authorization, &Delivery::Authorize(approval.clone())).await?;
    let response: Receipt = read_frame(&mut authorization).await?;
    ensure!(
        response == Receipt::Authorized,
        "The receiver declined authorization for this package"
    );
    drop(authorization);

    let mut socket = delivery_socket(host, device).await?;
    ensure!(
        registry.is_active(offer.settings.delivery)?,
        "Enrollment was revoked"
    );
    write_frame(&mut socket, &Delivery::Package(Box::new(offer.clone()))).await?;
    let mut receipt: Receipt = read_frame(&mut socket).await?;
    if receipt == Receipt::Ready {
        let stage = registry.staging(offer.settings.delivery);
        let artifact = offer.verify()?;
        let mut exe = tokio::fs::File::open(stage.join(CLIENT_EXE)).await?;
        let mut digest = package_digest(offer)?;
        copy_executable(&mut exe, &mut socket, artifact.artifact(), &mut digest).await?;
        ensure!(
            registry.is_active(offer.settings.delivery)?,
            "Enrollment was revoked"
        );
        ensure!(
            tailscale::authenticate(socket.peer_addr()?).await? == device.peer,
            "Delivery peer identity changed"
        );
        // The receiver verifies the complete signed executable before reading the seed.
        let seed = storage::unprotect(
            &storage::read_small(&stage.join(STAGED_KEY), 8192)?,
            &offer.settings.delivery,
        )?;
        ensure!(
            enrollment::public(&enrollment::pair(&seed)?) == offer.settings.client_public,
            "Staged key does not match enrollment"
        );
        ensure!(
            finish_package(digest, &seed) == approval.package_hash,
            "Staged package hash mismatch"
        );
        socket.write_all(&seed).await?;
        socket.shutdown().await?;
        receipt = read_frame(&mut socket).await?;
    }
    Ok(receipt)
}

async fn deliver(root: PathBuf, id: Id) -> Result<()> {
    let host = load_host(&root)?;
    let delivery_lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(format!("delivery-{}.lock", id_string(id))))?;
    delivery_lock
        .try_lock()
        .context("This enrollment is already being delivered")?;
    let registry = Registry(root);
    let device = registry.find(id)?.context("Unknown enrollment key ID")?;
    ensure!(!device.revoked, "Enrollment was revoked");
    if device.acknowledged && device.proved {
        return registry.cleanup(id);
    }
    let offer: Offer = serde_json::from_slice(&storage::read_small(
        &registry.staging(id).join(OFFER),
        3 * 1024 * 1024,
    )?)?;
    ensure!(
        offer.settings == device.settings
            && offer.settings.receiver.is_none_or(|receiver| receiver == device.receiver),
        "Staging does not match the registered device or receiver endpoint"
    );
    offer.verify()?;
    let approval: Approval = serde_json::from_slice(&storage::read_small(
        &registry.staging(id).join(APPROVAL),
        8192,
    )?)?;
    ensure!(
        approval.delivery == id
            && approval.offer_hash == offer.digest()?
            && approval.sender_node == host.node
            && approval.recipient_node == device.peer.node,
        "Staged approval does not match the registered package"
    );
    let mut attempt = 0_u32;
    loop {
        let result = tokio::select! {
            result = timeout(DELIVERY_TIMEOUT, send_once(&host, &registry, &device, &offer, &approval)) => {
                result.unwrap_or_else(|e| Err(e.into()))
            }
            _ = async {
                loop {
                    if !registry.is_active(id).unwrap_or(false) { break; }
                    sleep(Duration::from_millis(500)).await;
                }
            } => bail!("Enrollment is no longer active"),
        };
        match result {
            Ok(receipt) if receipt == enrollment::stored(&device.settings) => {
                return registry.acknowledge(id)
            }
            Ok(_) => bail!("The receiver rejected this delivery or returned a mismatched receipt"),
            Err(error)
                if error
                    .chain()
                    .any(|e| e.is::<std::io::Error>() || e.is::<tokio::time::error::Elapsed>()) =>
            {
                eprintln!("Waiting for the receiver for {}: {error:#}", id_string(id));
                sleep(enrollment::retry_delay(attempt)).await;
                attempt = attempt.saturating_add(1);
            }
            Err(error) => return Err(error),
        }
    }
}

fn id_string(id: Id) -> String {
    id.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn parse_id(text: &str) -> Result<Id> {
    ensure!(
        text.len() == 32 && text.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Invalid key ID"
    );
    let mut id = [0; 16];
    for (index, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)?;
    }
    Ok(id)
}

/// Deliver the verified release from the native installation running this client.
#[cfg(windows)]
pub fn send_native_client_key(install: &Path, command: &str) -> Result<String> {
    let fields: Vec<_> = command.split_whitespace().collect();
    let ["send-key", receiver, node, login] = fields.as_slice() else {
        bail!("Usage: send-key RECEIVER_IP:PORT RECEIVER_NODE RECEIVER_LOGIN");
    };
    let receiver = enrollment::endpoint(receiver.parse()?)?;
    let peer = Peer { node: (*node).into(), login: (*login).into() };
    peer.validate()?;
    let source = PackageSource::native(install, &std::env::current_exe()?)?;
    let root = native_enrollment_root(install);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let id = register(root.clone(), peer, receiver, &source, true).await?;
        timeout(Duration::from_secs(600), deliver(root, id))
            .await
            .context("The receiver did not confirm delivery in time")??;
        Ok(id_string(id))
    })
}

pub fn send_client_key(args: impl Iterator<Item = OsString>) -> Result<()> {
    let args: Vec<_> = args.collect();
    ensure!(args.len() == 7, "Usage: fuzukue-client --send-client-key ROOT NODE LOGIN RECEIVER_ENDPOINT FEED UPDATE_PUBLIC_KEY CHANNEL");
    command(std::iter::once(OsString::from("send-client-key")).chain(args))
}

pub fn command(args: impl Iterator<Item = OsString>) -> Result<()> {
    let args = args.collect::<Vec<_>>();
    let [verb, root, operands @ ..] = args.as_slice() else {
        bail!(USAGE)
    };
    let root = PathBuf::from(root);
    ensure!(root.is_absolute(), "Use an absolute enrollment root");
    let text = |value: &OsString| {
        value
            .clone()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid enrollment argument"))
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        match (verb.to_str(), operands) {
            (Some("init"), [node, endpoint]) => initialize(root, Host {
                node: text(node)?, endpoint: text(endpoint)?.parse()?,
            }).await,
            (Some(action @ ("register" | "send-client-key")), [node, login, receiver, feed, update_key, channel]) => {
                let send = action == "send-client-key";
                let source = PackageSource {
                    feed: feed.into(),
                    update_key: update_key.into(),
                    channel: text(channel)?,
                    native_exe: None,
                };
                let id = register(root.clone(), Peer { node: text(node)?, login: text(login)? },
                    text(receiver)?.parse()?, &source, send).await?;
                if send {
                    deliver(root, id).await?;
                }
                println!("{}", id_string(id));
                Ok(())
            }
            (Some("deliver"), [id]) => deliver(root, parse_id(&text(id)?)?).await,
            (Some("revoke"), [id]) => {
                let id = parse_id(&text(id)?)?;
                let registry = Registry(root);
                ensure!(registry.update(id, "UPDATE devices SET revoked = 1 WHERE id = ?1")?, "Unknown enrollment key ID");
                registry.cleanup(id)
            }
            (Some("list"), []) => {
                let registry = Registry(root);
                registry.sweep()?;
                let db = registry.open()?;
                let mut query = db.prepare("SELECT lower(hex(id)),node,login,created,acknowledged,proved,revoked FROM devices ORDER BY generation")?;
                let mut rows = query.query([])?;
                while let Some(row) = rows.next()? {
                    let (ack, proof, revoked): (bool, bool, bool) = (row.get(4)?, row.get(5)?, row.get(6)?);
                    println!("{}", serde_json::json!({
                        "key_id": row.get::<_, String>(0)?, "node": row.get::<_, String>(1)?,
                        "login": row.get::<_, String>(2)?, "created": row.get::<_, i64>(3)?,
                        "delivery_confirmed": ack,
                        "state": if revoked { "revoked" } else if proof { "enrolled" } else { "pending" },
                    }));
                }
                Ok(())
            }
            _ => bail!(USAGE),
        }
    })
}

const USAGE: &str = "fuzukue-server remote-enrollment init ROOT HNO3_NODE ENDPOINT
fuzukue-server remote-enrollment register ROOT ZNO_NODE ZNO_LOGIN RECEIVER_ENDPOINT FEED UPDATE_PUBLIC_KEY CHANNEL
fuzukue-server remote-enrollment deliver ROOT KEY_ID
fuzukue-server remote-enrollment list ROOT
fuzukue-server remote-enrollment revoke ROOT KEY_ID";

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tokio::net::TcpListener;

    pub(crate) fn listener_fixture(
        root: &Path,
        listener: SocketAddr,
        authorized: SocketAddr,
        unauthorized: SocketAddr,
    ) -> (RemoteAuth, Settings, Key) {
        let (mut auth, settings, peer, seed) = fixture(root);
        let other = Peer { node: "other-node".into(), login: peer.login.clone() };
        auth.test_transport = Some((listener, HashMap::from([(authorized, peer), (unauthorized, other)])));
        (auth, settings, seed)
    }

    pub(crate) fn fixture(root: &Path) -> (RemoteAuth, Settings, Peer, Key) {
        let registry = Registry(root.to_owned());
        registry.initialize().unwrap();
        let peer = Peer {
            node: "test-ZnO".into(),
            login: "zno@example.test".into(),
        };
        let private = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let (config, pin) = tls::server(private.as_ref()).unwrap();
        let seed = enrollment::random().unwrap();
        let settings = Settings {
            delivery: [3; 16],
            generation: 1,
            endpoint: "100.65.3.1:49964".parse().unwrap(),
            server_node: "test-HNO3".into(),
            client_node: peer.node.clone(),
            tls_pin: pin,
            client_public: enrollment::public(&enrollment::pair(&seed).unwrap()),
            receiver: Some("100.65.3.2:50210".parse().unwrap()),
        };
        registry.open().unwrap().execute(
            "INSERT INTO devices(id,generation,node,login,settings,receiver,created) VALUES (?1,1,?2,?3,?4,'100.65.3.2:50210',0)",
            params![&settings.delivery[..], peer.node, peer.login, serde_json::to_string(&settings).unwrap()],
        ).unwrap();
        fs::create_dir(registry.staging(settings.delivery)).unwrap();
        let auth = RemoteAuth {
            local: settings.endpoint,
            registry,
            acceptor: TlsAcceptor::from(config),
            pin,
            node: settings.server_node.clone(),
            attempts: Mutex::default(),
            #[cfg(feature = "dev-relay")]
            dev_device: None,
            test_transport: None,
        };
        (auth, settings, peer, seed)
    }

    fn source_fixture(install: &Path, offer: &Offer, executable: &[u8]) -> Result<PathBuf> {
        use fuzukue_server_protocol::{signed_update, update::FEED_SOURCE_FILE};
        use serde_json::json;

        let picked = offer.verify()?;
        let revision = &picked.head.revision;
        let executable_path = install.join("versions").join(revision).join("client").join(CLIENT_EXE);
        let feed = install.join("signed-feed");
        let head_dir = feed.join("channels").join(&offer.channel);
        let release_dir = feed.join("releases").join(revision);
        fs::create_dir_all(executable_path.parent().unwrap())?;
        fs::create_dir_all(&head_dir)?;
        fs::create_dir_all(&release_dir)?;
        fs::write(&executable_path, executable)?;
        fs::write(head_dir.join("manifest.json"), STANDARD.decode(&offer.signed_head)?)?;
        fs::write(release_dir.join("manifest.json"), STANDARD.decode(&offer.manifest)?)?;
        fs::write(install.join(FEED_SOURCE_FILE), feed.to_string_lossy().as_bytes())?;
        fs::write(install.join("trusted-public-key"), offer.update_public)?;
        let version = json!({
            "revision": revision,
            "digest": picked.head.manifest_sha256,
            "protocol": picked.release.protocol,
        });
        fs::write(install.join("state.json"), serde_json::to_vec(&json!({
            "schema": signed_update::SCHEMA,
            "channel": offer.channel,
            "sequence": picked.head.sequence,
            "channel_revision": revision,
            "channel_digest": picked.head.manifest_sha256,
            "current": { "client": version, "server": version, "toryo": version },
        }))?)?;
        Ok(executable_path)
    }

    #[tokio::test]
    async fn selected_native_installation_supplies_its_own_signed_package() -> Result<()> {
        use crate::enrollment_receiver::enrollment_tests::signed_fixture;

        let home = tempfile::tempdir()?;
        use fuzukue_server_protocol::update::LOCAL_FEED_DIR;

        let first = home.path().join("first-install");
        let second = home.path().join("second-install");
        let (first_offer, first_exe, _, _) = signed_fixture([3; 16], 1, "dogfood", 12);
        let (second_offer, second_exe, _, _) = signed_fixture([4; 16], 1, "dogfood", 13);
        let first_exe_path = source_fixture(&first, &first_offer, &first_exe)?;
        let second_exe_path = source_fixture(&second, &second_offer, &second_exe)?;
        for (install, port) in [(&first, 49964), (&second, 49965)] {
            let root = install.join("remote-enrollment");
            fs::create_dir(&root)?;
            let endpoint = SocketAddr::new("100.65.2.1".parse()?, port);
            let host = Host { node: "test-HNO3".into(), endpoint };
            fs::write(root.join(SERVER_FILE), serde_json::to_vec(&host)?)?;
            assert_eq!(native_enrollment_root(install), root);
            assert_eq!(configured_endpoint(&root)?, Some(endpoint));
        }
        let shared_head = home.path().join(LOCAL_FEED_DIR).join("channels/dogfood");
        fs::create_dir_all(&shared_head)?;
        fs::write(shared_head.join("manifest.json"), STANDARD.decode(&first_offer.signed_head)?)?;

        for (install, executable_path, offer, expected_executable) in [
            (&first, &first_exe_path, &first_offer, &first_exe),
            (&second, &second_exe_path, &second_offer, &second_exe),
        ] {
            let source = PackageSource::native(install, executable_path)?;
            assert_eq!(source.channel, offer.channel);
            assert_eq!(source.update_key, install.join("trusted-public-key"));
            assert_eq!(source.feed, install.join("signed-feed"));
            let release = source.read()?;
            assert_eq!(STANDARD.encode(&release.metadata.channel), offer.signed_head);
            let stage = tempfile::tempdir()?;
            stage_client(&source, &release, offer, stage.path()).await?;
            assert_eq!(fs::read(stage.path().join(CLIENT_EXE))?, *expected_executable);
        }

        assert!(PackageSource::native(&first, &second_exe_path).is_err());
        let source = PackageSource::native(&second, &second_exe_path)?;
        let release = source.read()?;
        fs::write(&second_exe_path, &first_exe)?;
        let stage = tempfile::tempdir()?;
        assert!(stage_client(&source, &release, &second_offer, stage.path()).await.is_err());
        Ok(())
    }

    #[test]
    fn live_receiver_migration_keeps_each_instances_key() -> Result<()> {
        let root = tempfile::tempdir()?;
        let registry = Registry(root.path().to_owned());
        registry.initialize()?;
        let db = registry.open()?;
        db.execute_batch("DROP INDEX live_receiver; CREATE UNIQUE INDEX live_node ON devices(node) WHERE revoked=0")?;
        let peer = Peer { node: "test-ZnO".into(), login: "zno@example.test".into() };
        let first = "100.65.3.2:49975".parse()?;
        let second = "100.65.3.2:49976".parse()?;
        let insert = |id: u8, endpoint: SocketAddr| db.execute(
            "INSERT INTO devices (id,generation,node,login,settings,receiver,created)
             VALUES (?1,?2,?3,?4,'{}',?5,0)",
            params![&[id;16][..], id, peer.node, peer.login, endpoint.to_string()],
        );
        insert(1, first)?;
        registry.initialize()?;
        insert(2, second)?;
        registry.initialize()?;
        assert_eq!(active_delivery(&db, &peer, first)?, Some([1; 16]));
        assert_eq!(active_delivery(&db, &peer, second)?, Some([2; 16]));
        assert!(insert(3, first).is_err());
        let wrong_login = Peer { login: "other@example.test".into(), ..peer };
        assert!(active_delivery(&db, &wrong_login, second).is_err());
        Ok(())
    }

    async fn attempt(
        auth: &RemoteAuth,
        settings: &Settings,
        peer: &Peer,
        seed: &Key,
    ) -> (Result<()>, Result<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = async {
            let (stream, _) = listener.accept().await?;
            let (_, _) = auth
                .authenticate_peer(stream, peer, std::future::ready(Ok(true)))
                .await?;
            Ok(())
        };
        let client = async {
            let stream = TcpStream::connect(address).await?;
            tls::authenticate(stream, settings, seed).await?;
            Ok(())
        };
        timeout(IO_TIMEOUT, async { tokio::join!(server, client) })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn enrollment_uses_pinned_tls_registered_key_and_current_node() {
        let root = tempfile::tempdir().unwrap();
        let (auth, settings, peer, seed) = fixture(root.path());
        let id = settings.delivery;
        let mut bad_tls = settings.clone();
        bad_tls.tls_pin[0] ^= 1;
        let (server, client) = attempt(&auth, &bad_tls, &peer, &seed).await;
        assert!(server.is_err());
        assert!(client.unwrap_err().is::<enrollment::Reprovision>());

        let mut other_peer = peer.clone();
        other_peer.node = "test-different-node".into();
        let (server, client) = attempt(&auth, &settings, &other_peer, &seed).await;
        assert!(server.is_err());
        assert!(client.unwrap_err().is::<enrollment::Reprovision>());

        let wrong_seed = enrollment::random().unwrap();
        let mut wrong_key = settings.clone();
        wrong_key.client_public = enrollment::public(&enrollment::pair(&wrong_seed).unwrap());
        let (server, client) = attempt(&auth, &wrong_key, &peer, &wrong_seed).await;
        assert!(server.is_err());
        assert!(client.unwrap_err().is::<enrollment::Reprovision>());
        assert!(!auth.registry.find(id).unwrap().unwrap().proved);

        let (server, client) = attempt(&auth, &settings, &peer, &seed).await;
        server.unwrap();
        client.unwrap();
        assert!(auth.registry.find(id).unwrap().unwrap().proved);
        assert!(auth.registry.staging(id).is_dir());
        auth.registry.acknowledge(id).unwrap();
        assert!(!auth.registry.staging(id).exists());

        auth.registry
            .update(id, "UPDATE devices SET revoked = 1 WHERE id = ?1")
            .unwrap();
        assert!(auth
            .expires(id, peer.clone(), settings.endpoint)
            .await
            .is_err());
        let (server, client) = attempt(&auth, &settings, &peer, &seed).await;
        assert!(server.is_err());
        assert!(client.unwrap_err().is::<enrollment::Reprovision>());
    }

    #[test]
    fn enrollment_proof_is_bound_to_nonce_endpoint_and_tls_connection() {
        let root = tempfile::tempdir().unwrap();
        let (_, settings, _, seed) = fixture(root.path());
        let device = enrollment::pair(&seed).unwrap();
        let nonce = [8; 32];
        let binding = [9; 32];
        let signed = device.sign(&enrollment::proof_message(&settings, nonce, binding));
        let verify = |settings: &Settings, nonce, binding| {
            enrollment::verify_proof(
                settings.client_public,
                settings,
                nonce,
                binding,
                signed.as_ref(),
            )
        };
        verify(&settings, nonce, binding).unwrap();
        assert!(verify(&settings, [4; 32], binding).is_err());
        assert!(verify(&settings, nonce, [3; 32]).is_err());
        let mut other = settings.clone();
        other.endpoint.set_port(other.endpoint.port() + 1);
        assert!(verify(&other, nonce, binding).is_err());
        let mut other = settings.clone();
        let receiver = other.receiver.as_mut().unwrap();
        receiver.set_port(receiver.port() + 1);
        assert!(verify(&other, nonce, binding).is_err());
    }
}
