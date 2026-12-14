use std::{
    io::ErrorKind,
    net::SocketAddr,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Instant,
};

use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::enrollment::{
    self, storage, tls, Reprovision, Settings, CREDENTIAL, REMOTE_SETTINGS,
};
use smol::{net::TcpStream, Timer};
use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};

use crate::wire::WireStream;

static REMOTE: OnceLock<Remote> = OnceLock::new();

pub(super) struct Remote {
    root: PathBuf,
    settings: Settings,
    retry: Mutex<Retry>,
}

#[derive(Default)]
struct Retry {
    attempt: u32,
    next: Option<Instant>,
    stopped: Option<&'static str>,
}

pub(super) fn initialize(address: Option<SocketAddr>) -> Result<Option<SocketAddr>> {
    let root = std::env::current_exe()?
        .parent()
        .context("Client has no installation directory")?
        .to_path_buf();
    #[cfg(all(windows, feature = "dev-relay"))]
    if std::env::var_os("FUZUKUE_REMOTE_ENROLLED").is_some() {
        return activate(root.join("identity"), address).map(Some);
    }
    let exists = |name| -> Result<bool> {
        match std::fs::symlink_metadata(root.join(name)) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    };
    if !(exists(REMOTE_SETTINGS)?
        || exists(CREDENTIAL)?
        || exists("offer.sha256")?
        || std::env::var_os("FUZUKUE_REMOTE_ENROLLED").is_some())
    {
        return Ok(address);
    }
    activate(root, address).map(Some)
}

pub(super) fn activate(root: PathBuf, address: Option<SocketAddr>) -> Result<SocketAddr> {
    let settings = Settings::load(&root)
        .map_err(|_| Reprovision("The saved enrollment settings are invalid"))?;
    ensure!(
        address.is_none_or(|address| address == settings.endpoint),
        "This client is enrolled for a different endpoint"
    );
    let endpoint = settings.endpoint;
    REMOTE
        .set(Remote {
            root,
            settings,
            retry: Mutex::default(),
        })
        .map_err(|_| anyhow::anyhow!("This window already has an enrolled identity"))?;
    Ok(endpoint)
}

pub(super) fn configured() -> Option<&'static Remote> {
    REMOTE.get()
}

pub(super) fn permanent(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Reprovision>().is_some()
}

impl Remote {
    pub(super) async fn wait(&self, address: SocketAddr) -> Result<()> {
        ensure!(
            address == self.settings.endpoint,
            "This client is enrolled for a different endpoint"
        );
        loop {
            let (next, stopped) = {
                let retry = self.retry.lock().unwrap();
                (retry.next, retry.stopped)
            };
            if let Some(reason) = stopped {
                return Err(Reprovision(reason).into());
            }
            match next {
                Some(next) if next > Instant::now() => {
                    Timer::at(next).await;
                }
                _ => return Ok(()),
            }
        }
    }

    pub(super) fn observe(&self, result: &Result<impl Sized>) {
        let mut retry = self.retry.lock().unwrap();
        match result {
            Ok(_) => {
                retry.attempt = 0;
                retry.next = None;
            }
            Err(error) => {
                if let Some(reason) = error.downcast_ref::<Reprovision>() {
                    retry.stopped = Some(reason.0);
                } else if retry.next.is_none_or(|next| next <= Instant::now()) {
                    retry.next = Some(Instant::now() + enrollment::retry_delay(retry.attempt));
                    retry.attempt = retry.attempt.saturating_add(1);
                }
            }
        }
    }

    pub(super) async fn stream(&self, stream: TcpStream) -> Result<Box<dyn WireStream>> {
        // Filesystem and OS key-store calls are synchronous on Windows. Never
        // hold up the GPUI thread while a background subscription connects.
        let path = self.root.join(CREDENTIAL);
        let delivery = self.settings.delivery;
        let seed = smol::unblock(move || {
            let file = storage::read_small(&path, 8192)
                .map_err(|_| Reprovision("The protected device key is missing or invalid"))?;
            storage::unprotect(&file, &delivery)
                .map_err(|_| Reprovision("Windows could not open the protected device key"))
        }).await?;
        let stream = tls::authenticate(stream.compat(), &self.settings, &seed).await?;
        Ok(Box::new(stream.compat()))
    }
}
