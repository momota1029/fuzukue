//! Windows end of the opt-in Dev relay. No native installation or feed lookup.
use super::*;
use crate::dev_handoff::{read_bootstrap, Identity, Instance, Kind};
use std::{
    net::Ipv4Addr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tokio::{io::AsyncReadExt, net::TcpListener, task::JoinSet};

mod provision;
pub(crate) mod publication;
pub use provision::client;
use publication::Publication;

// Only the CLI deadline is transient. A different identity, invalid response
// or revocation still fails immediately. The caller owns the overall deadline
// (handshake, session lifetime, or supervisor pipe).
pub(super) async fn retry_identity<T, F: std::future::Future<Output = Result<T>>>(
    local: Option<&AtomicBool>,
    mut query: impl FnMut() -> F,
) -> Result<T> {
    let mut seconds = 1;
    loop {
        match query().await {
            Err(error) if error.is::<tokio::time::error::Elapsed>() => {
                let scope = if let Some(ready) = local {
                    ready.store(false, Ordering::Release);
                    "local"
                } else {
                    "peer"
                };
                eprintln!(
                    "Dev relay {scope}: Tailscale identity query timed out, retrying in {seconds}s"
                );
                sleep(Duration::from_secs(seconds)).await;
                seconds = (seconds * 2).min(30);
            }
            result => {
                if result.is_ok() && seconds > 1 {
                    if let Some(ready) = local {
                        ready.store(true, Ordering::Release);
                        eprintln!("Dev relay local: Tailscale identity verified");
                    }
                }
                return result;
            }
        }
    }
}

fn local_app_data() -> Result<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("Missing Windows profile")?);
    ensure!(local.is_absolute(), "Expected an absolute Windows profile");
    #[cfg(windows)]
    ensure!(
        matches!(local.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_))),
        "Expected a local Windows profile"
    );
    Ok(local)
}

fn private_dir(name: &str) -> Result<PathBuf> {
    let root = local_app_data()?.join(name);
    storage::private_root(&root)?;
    Ok(root)
}

impl RemoteAuth {
    pub(super) fn check_dev(&self, id: Id, expected: &Identity) -> Result<()> {
        let settings = &expected.settings;
        ensure!(
            id == settings.delivery
                && settings.server_node == self.node
                && settings.endpoint == self.local
                && settings.tls_pin == self.pin,
            "Different Dev host or device"
        );
        let db = self.registry.open()?;
        let (count, matching): (i64, i64) = db.query_row(
            "SELECT COUNT(*), COUNT(*) FILTER (WHERE id=?1 AND generation=?2 AND node=?3
             AND login=?4 AND settings=?5 AND acknowledged=1) FROM devices WHERE revoked=0",
            params![
                &id[..],
                i64::try_from(settings.generation)?,
                expected.peer.node,
                expected.peer.login,
                serde_json::to_string(settings)?
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        ensure!(
            count == 1 && matching == 1,
            "Expected exactly the pinned Dev enrollment"
        );
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    instance: Instance,
    port: u16,
    pin: Key,
    current: Option<enrollment::dev::Current>,
}

impl Target {
    async fn connect(&self, kind: Kind) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
        let socket = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).await?;
        socket.set_nodelay(true)?;
        self.instance.connect(socket, self.pin, kind).await
    }

    async fn session(
        &self,
        auth: Arc<RemoteAuth>,
        socket: TcpStream,
        publication: Option<Arc<Publication>>,
        local: Arc<AtomicBool>,
    ) -> Result<()> {
        socket.set_nodelay(true)?;
        let (remote, id, peer, address) = timeout(IO_TIMEOUT, auth.authenticate(socket)).await??;
        let device = &self.instance.device;
        ensure!(
            local.load(Ordering::Acquire) && id == device.settings.delivery && peer == device.peer,
            "Unexpected Dev peer"
        );
        auth.check(id)?;
        tokio::select! {
            result = auth.expires(id, peer, address) => result,
            result = publication::route(&auth, id, remote, publication.as_deref(), self.connect(Kind::Client)) => result,
        }
    }

    async fn serve(self, root: PathBuf) -> Result<()> {
        let device = &self.instance.device;
        device.validate()?;
        let endpoint = device.settings.endpoint;
        let local = Arc::new(AtomicBool::new(true));
        let mut auth =
            retry_identity(Some(&local), || RemoteAuth::load(root.clone(), endpoint)).await?;
        auth.dev_device = Some(device.clone());
        let id = device.settings.delivery;
        auth.check(id)?;
        let auth = Arc::new(auth);
        // The listener may exist only while this exact WSL server is alive.
        let publication = self
            .current
            .clone()
            .map(|current| {
                Publication::open(
                    current,
                    &std::env::current_exe()?,
                    fuzukue_server_protocol::update::BUILD_ID,
                )
                .map(Arc::new)
            })
            .transpose()?;
        let mut lease = timeout(IO_TIMEOUT, self.connect(Kind::Lease)).await??;
        let listener = TcpListener::bind(endpoint).await?;
        ensure!(listener.local_addr()? == endpoint, "Wrong Dev listener");
        eprintln!("Dev relay ready {endpoint}");
        let mut sessions = JoinSet::new();
        let mut guard = interval(Duration::from_millis(500));
        // Keep polling the lease, registry and existing sessions during CLI
        // timeouts. New connections require a successful local check again.
        let check_local = async {
            loop {
                sleep(Duration::from_secs(15)).await;
                retry_identity(Some(&local), || {
                    tailscale::check_local(endpoint, &auth.node)
                })
                .await?;
            }
        };
        tokio::pin!(check_local);
        let target = Arc::new(self);
        loop {
            tokio::select! {
                _ = lease.read_u8() => bail!("Dev server disconnected"),
                _ = guard.tick() => auth.check(id)?,
                result = &mut check_local => return result,
                Some(_) = sessions.join_next() => {}
                accepted = listener.accept() => {
                    let (socket, _) = accepted?;
                    if local.load(Ordering::Acquire) && sessions.len() < 64 {
                        let (auth, target) = (auth.clone(), target.clone());
                        let image = publication.clone();
                        let ready = local.clone();
                        sessions.spawn(async move { target.session(auth, socket, image, ready).await });
                    }
                }
            }
        }
    }
}

// Recheck the registry before passing any newly received request bytes.
// The expiry task separately cancels long-lived downloads and subscriptions.
pub(crate) async fn bridge(
    auth: &RemoteAuth,
    id: Id,
    remote: impl AsyncRead + AsyncWrite + Unpin,
    server: impl AsyncRead + AsyncWrite + Unpin,
) -> Result<()> {
    let (mut input, mut output) = tokio::io::split(remote);
    let (mut replies, mut requests) = tokio::io::split(server);
    let upstream = async {
        let mut buf = [0; 16384];
        loop {
            let size = input.read(&mut buf).await?;
            if size == 0 {
                return Ok(());
            }
            auth.check(id)?;
            requests.write_all(&buf[..size]).await?;
            requests.flush().await?;
        }
    };
    tokio::select! {
        result = upstream => result,
        result = tokio::io::copy(&mut replies, &mut output) => {
            result?;
            timeout(IO_TIMEOUT, output.shutdown()).await??;
            Ok(())
        }
    }
}

pub fn command(args: Vec<OsString>) -> Result<()> {
    ensure!(
        cfg!(all(windows, target_arch = "x86_64")),
        "Expected Windows x64"
    );
    let root = private_dir("fuzukue-dev-relay")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    if args.as_slice() == [std::ffi::OsStr::new("run")] {
        let target: Target = read_bootstrap()?;
        // A blocking Tokio stdin reader would keep runtime shutdown waiting
        // after loss of the WSL lease. A detached OS thread has no such join.
        let (closed, eof) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = std::io::stdin().read(&mut [0]);
            let _ = closed.send(());
        });
        return runtime.block_on(async {
            tokio::select! {
                biased;
                _ = eof => Ok(()),
                result = target.serve(root) => result,
            }
        });
    }
    runtime.block_on(provision::manage(root, &args))
}

#[cfg(test)]
pub(crate) fn fixture(root: &Path) -> Result<(RemoteAuth, Identity, Key)> {
    let (mut auth, mut settings, peer, seed) = super::tests::fixture(root);
    settings.receiver = None;
    auth.registry.open()?.execute(
        "UPDATE devices SET settings=?1, acknowledged=1",
        [serde_json::to_string(&settings)?],
    )?;
    let device = Identity { peer, settings };
    auth.dev_device = Some(device.clone());
    auth.check(device.settings.delivery)?;
    Ok((auth, device, seed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dev_relay_retries_only_tailscale_timeouts_and_pauses_admission() -> Result<()> {
        let ready = AtomicBool::new(true);
        let mut attempts = 0;
        let check = retry_identity(Some(&ready), || {
            attempts += 1;
            let attempt = attempts;
            async move {
                if attempt == 1 {
                    timeout(Duration::ZERO, std::future::pending::<()>())
                        .await
                        .context("Tailscale identity query timed out")?;
                }
                Ok(())
            }
        });
        tokio::pin!(check);
        assert!(timeout(Duration::from_millis(100), &mut check)
            .await
            .is_err());
        assert!(!ready.load(Ordering::Acquire));
        timeout(Duration::from_secs(2), check).await??;
        assert!(ready.load(Ordering::Acquire));
        let mismatch = retry_identity::<(), _>(None, || async { bail!("identity changed") });
        assert!(timeout(Duration::from_millis(100), mismatch)
            .await?
            .is_err());
        Ok(())
    }

    #[tokio::test]
    async fn dev_relay_denies_other_node_login_key_and_ambiguous_registry() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (auth, device, seed) = fixture(root.path())?;
        let id = device.settings.delivery;
        for variation in 0..5 {
            let (mut peer, mut settings, mut key) =
                (device.peer.clone(), device.settings.clone(), seed);
            match variation {
                0 => peer.node.push('X'),
                1 => peer.login.push('X'),
                2 => settings.delivery[0] ^= 1,
                3 => {
                    key[0] ^= 1;
                    settings.client_public = enrollment::public(&enrollment::pair(&key)?);
                }
                _ => {} // WhoIs changes after the challenge
            }
            let (left, right) = tokio::io::duplex(8192);
            let (server, client) = tokio::join!(
                auth.authenticate_peer(left, &peer, async { Ok(variation != 4) }),
                tls::authenticate(right, &settings, &key)
            );
            assert!(server.is_err() && client.is_err());
        }
        assert!(!auth.registry.find(id)?.unwrap().proved);
        let db = auth.registry.open()?;
        db.execute(
            "INSERT INTO devices SELECT zeroblob(16),2,node,login,settings,'127.0.0.1:0',
                    created,acknowledged,proved,revoked FROM devices",
            [],
        )?;
        assert!(auth.check(id).is_err());
        db.execute("UPDATE devices SET revoked=1 WHERE generation=2", [])?;
        auth.check(id)?;
        db.execute("UPDATE devices SET login='changed' WHERE generation=1", [])?;
        assert!(auth.check(id).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn dev_relay_revocation_blocks_next_request_and_expires_idle_streams() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (auth, device, _) = fixture(root.path())?;
        let id = device.settings.delivery;
        let (mut client, relay) = tokio::io::duplex(256);
        let (backend, mut server) = tokio::io::duplex(256);
        let requests = async {
            client.write_all(b"hello").await?;
            server.read_exact(&mut [0; 5]).await?;
            auth.registry
                .update(id, "UPDATE devices SET revoked=1 WHERE id=?1")?;
            client.write_all(b"rejected").await?;
            assert_eq!(server.read(&mut [0]).await?, 0);
            Ok::<_, anyhow::Error>(())
        };
        let (result, exercise) = tokio::join!(bridge(&auth, id, relay, backend), requests);
        exercise?;
        assert!(result.is_err());
        let expired = timeout(
            Duration::from_secs(2),
            auth.expires(id, device.peer, "100.65.3.2:49999".parse()?),
        )
        .await?;
        assert!(expired.is_err());
        Ok(())
    }
}
