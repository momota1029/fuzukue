//! One writer per history directory. Only its lock holder may publish a
//! rendezvous file. A launcher can join that writer without opening the store.
use crate::{store, Server};
use anyhow::{bail, ensure, Context, Result};
use fuzukue_v3::{wire, Reply, Request};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, TryLockError},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

mod activity;
mod control;
pub(crate) use activity::{Activity, Connection};
pub(crate) use control::probe;

const SESSION: &str = "server-session.json";
const MAX_CONNECTIONS: usize = 24;

// On Windows the server must be launched without inheriting any of the
// supervisor's pipes. Publish one complete reply to a unique, private file.
#[derive(Default)]
pub struct Announcement(pub Option<PathBuf>);
impl Announcement {
    pub fn send(&mut self, message: &str) -> Result<()> {
        if let Some(path) = self.0.take() {
            store::stage(&path, message.as_bytes())?.persist_noclobber(path)?;
        } else {
            println!("{message}");
        }
        Ok(())
    }
}

pub fn lock(home: &Path) -> Result<File> {
    fs::create_dir_all(home)?;
    Ok(File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(home.join("server.lock"))?)
}

#[derive(Serialize, Deserialize)]
struct Session {
    #[serde(default)]
    id: String,
    address: SocketAddr,
    tls: bool,
    desktop: Option<String>,
    demo: bool,
}

// The file is private (a NamedTempFile in the user's history directory).
// Remove it before releasing server.lock, including on a startup error.
pub struct Published {
    path: PathBuf,
    pending: PathBuf,
    // Shared read lock distinguishes a live announcement from an older
    // one left behind while a new owner is still starting.
    lease: same_file::Handle,
    owner: same_file::Handle,
}
impl Drop for Published {
    fn drop(&mut self) {
        if same_file::Handle::from_path(&self.path).is_ok_and(|file| file == self.lease) {
            let _ = fs::remove_file(&self.path);
        }
        let _ = fs::remove_file(&self.pending);
    }
}

impl Session {
    fn announce(&self, reply: &mut Announcement) -> Result<()> {
        if let Some(key) = &self.desktop {
            reply.send(&format!("LISTEN {} {key}", self.address))
        } else {
            reply.send(&format!(
                "CONNECT {} {}",
                self.address,
                if self.tls { "tls" } else { "plain" }
            ))
        }
    }

    fn join(&self, home: &Path, root: &Path, demo: bool, client_tls: Option<&Path>) -> Result<()> {
        ensure!(
            fs::read_to_string(home.join("root"))? == root.canonicalize()?.to_string_lossy(),
            "The running server uses a different document folder."
        );
        ensure!(
            self.demo == demo,
            "The running server uses a different chat mode (Codex/demo)."
        );
        if let Some(key) = &self.desktop {
            ensure!(
                !self.tls
                    && self.address.ip().is_loopback()
                    && key.len() == 32
                    && key.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid desktop session"
            );
        }
        let tls = if self.tls {
            Some(client_tls.context("The running server requires a client certificate. Use Client -Connect with -Tls, or set client/local-tls.txt.")?)
        } else {
            None
        };
        let endpoint = wire::Endpoint::new(self.address, tls)?;
        // A crash can leave a stale address. Do not send the desktop key to
        // a listener found there, or attach to a different history directory.
        let space = fs::read_to_string(home.join("space"))?;
        ensure!(
            matches!(endpoint.connection().call(Request::MemorySpace)?, Reply::MemorySpace { key } if key == space),
            "The running server does not match this history directory."
        );
        Ok(())
    }
}

pub fn acquire(
    home: &Path,
    root: &Path,
    reuse: bool,
    demo: bool,
    client_tls: Option<&Path>,
    reply: &mut Announcement,
) -> Result<Option<File>> {
    let lock = lock(home)?;
    let deadline = Instant::now() + Duration::from_secs(4);
    let path = home.join(SESSION);
    let mut retry = true;
    loop {
        match lock.try_lock() {
            Ok(()) => {
                // Ignore an announcement left behind by a crashed process.
                match fs::remove_file(&path) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                }
                return Ok(Some(lock));
            }
            // A status probe holds a shared lock for only one syscall.
            // Do not turn that into a spurious conflict for a new launch.
            Err(TryLockError::WouldBlock) if retry => {
                retry = false;
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(TryLockError::WouldBlock) if reuse => {}
            Err(TryLockError::WouldBlock) => bail!("この保存先を使用中のサーバーがあります"),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
        // Two launchers may arrive before the first has bound its port.
        match fs::read(&path) {
            Ok(bytes) => {
                let session: Session = serde_json::from_slice(&bytes)?;
                let joined = session.join(home, root, demo, client_tls);
                // A closing server can release its port between the read and
                // the handshake. Retry only if that generation went away.
                // Older servers have no id and retain the original handshake.
                if !session.id.is_empty()
                    && !control::current(home)
                        .is_ok_and(|now| now.is_some_and(|current| current.id == session.id))
                {
                    ensure!(Instant::now() < deadline, "Server changed during reuse");
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                joined?;
                session.announce(reply)?;
                return Ok(None);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                return Err(e).context(
                    "Server in use. For older servers use Client -Connect and, if required, -Tls.",
                )
            }
        }
    }
}

pub fn publish(
    server: &Server,
    tls: bool,
    reply: &mut Announcement,
    owner: same_file::Handle,
) -> Result<Published> {
    let session = Session {
        id: control::nonce(),
        address: server.address,
        tls,
        desktop: server.desktop.clone(),
        demo: server.demo,
    };
    let path = server.home.join(SESSION);
    let stage = store::stage(&path, &serde_json::to_vec(&session)?)?;
    stage.as_file().try_lock_shared()?;
    let published = Published {
        pending: control::pending(&server.home, &session.id),
        lease: same_file::Handle::from_file(stage.persist(&path)?)?,
        owner,
        path,
    };
    if server.desktop.is_some() {
        session.announce(reply)?;
    } else {
        println!("LISTEN {}", server.address);
    }
    Ok(published)
}

pub async fn listen(
    server: &Server,
    socket: std::net::TcpListener,
    listener: wire::Listener,
    keep_alive: bool,
    published: &Published,
) -> Result<()> {
    socket.set_nonblocking(true)?;
    let socket = tokio::net::TcpListener::from_std(socket)?;
    let limit = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let activity = &server.office.activity;
    let started = Instant::now();
    let mut check = tokio::time::interval(Duration::from_millis(250));
    loop {
        let (stream, _) = tokio::select! {
            incoming = socket.accept() => incoming?,
            _ = check.tick() => {
                match published.stop_requested(server) {
                    Ok(true) => return Ok(()),
                    Ok(false) => {}
                    Err(e) => eprintln!("session control: {e:#}"),
                }
                if !keep_alive && limit.available_permits() == MAX_CONNECTIONS {
                    let idle = match activity.last() {
                        Some(at) => at.elapsed() >= Duration::from_secs(if server.desktop.is_some() { 3 } else { 15 }),
                        None => server.desktop.is_some() && started.elapsed() >= Duration::from_secs(45),
                    };
                    if idle && activity.stop(server) {
                        return Ok(());
                    }
                }
                continue;
            }
        };
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let stream = stream.into_std()?;
        stream.set_nonblocking(false)?;
        let server = server.clone();
        let listener = listener.clone();
        let activity = activity.clone();
        std::thread::spawn(move || {
            let _permit = permit;
            let result = (|| -> Result<()> {
                // Detect a lost host even while its desk is in the background.
                socket2::SockRef::from(&stream).set_tcp_keepalive(
                    &socket2::TcpKeepalive::new()
                        .with_time(Duration::from_secs(30))
                        .with_interval(Duration::from_secs(5)),
                )?;
                let mut connection = Connection::new(listener.accept(stream)?, activity.clone());
                // A TCP-only readiness probe never arms automatic shutdown.
                let first = wire::read_request(&mut connection.pipe)?;
                let result = server.serve(connection, first);
                activity.disconnected();
                result
            })();
            if let Err(e) = result {
                if e.downcast_ref::<std::io::Error>().is_none() {
                    eprintln!("connection: {e:#}");
                }
            }
        });
    }
}
