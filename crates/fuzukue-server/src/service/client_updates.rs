use super::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, Result, error, send};
use anyhow::{Context as _, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use fuzukue_server_protocol::{
    Response,
    signed_update::Platform,
    update::{ClientIdentity, ClientUpdate, DEFAULT_CHANNEL},
};
use serde::Deserialize;
use std::{io::Read as _, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::{mpsc, watch};
use toryo_core::update_channel::ClientRelease;

pub(super) const WRITE_TIMEOUT: Duration = Duration::from_secs(15);

async fn send_download(output: &mut (impl AsyncWrite + Unpin), response: Response) -> Result<()> {
    tokio::time::timeout(WRITE_TIMEOUT, async {
        send(output, response).await?;
        output.flush().await?;
        Ok(())
    })
    .await?
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Feed {
    feed: PathBuf,
    trusted_public_key: PathBuf,
    channel: String,
}

impl Feed {
    pub(super) fn configured(settings: &super::Settings) -> Option<Self> {
        settings.client_update.clone().or_else(|| {
            let install = PathBuf::from(std::env::var_os("FUZUKUE_UPDATE_INSTALL")?);
            let channel = std::env::var("FUZUKUE_UPDATE_CHANNEL").ok()
                .or_else(|| toryo_core::update_channel::status(&install).ok().map(|state| state.channel))
                .unwrap_or_else(|| DEFAULT_CHANNEL.into());
            let feed = std::env::var_os("FUZUKUE_UPDATE_FEED")
                .or_else(|| std::env::var_os("FUZUKUE_DOGFOOD_FEED"))
                .map(PathBuf::from)
                .unwrap_or_else(|| toryo_core::update_channel::installed_feed(&install, &channel));
            Some(Self { feed, trusted_public_key: install.join("trusted-public-key"), channel })
        })
    }

    fn read(&self) -> Result<ClientRelease> {
        ClientRelease::read(&self.feed, &self.channel, &self.trusted_public_key)
    }
}

#[derive(Default)]
pub(super) struct Updates {
    release: watch::Sender<Option<Arc<ClientRelease>>>,
}

impl Updates {
    pub(super) fn has_sequence(&self, sequence: u64) -> bool {
        self.release.borrow().as_ref().is_some_and(|release| release.sequence() == sequence)
    }

    fn publish(&self, release: ClientRelease) {
        self.release.send_if_modified(|current| {
            if current
                .as_ref()
                .is_some_and(|current| current.sequence() >= release.sequence())
            {
                return false;
            }
            *current = Some(Arc::new(release));
            true
        });
    }

    pub(super) async fn watch_feed(&self, feed: Feed) -> Result<()> {
        let mut clock = tokio::time::interval(Duration::from_secs(15));
        clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_error = None;
        loop {
            clock.tick().await;
            let feed = feed.clone();
            match tokio::task::spawn_blocking(move || feed.read()).await? {
                Ok(release) => {
                    last_error = None;
                    self.publish(release);
                }
                Err(error) => {
                    let detail = format!("{error:#}");
                    if last_error.as_ref() != Some(&detail) {
                        eprintln!("fuzukue-server client update feed: {detail}");
                        last_error = Some(detail);
                    }
                }
            }
        }
    }

    pub(super) async fn subscribe(
        &self,
        client: ClientIdentity,
        input: &mut (impl AsyncRead + Unpin),
        output: &mut (impl AsyncWrite + Unpin),
    ) -> Result<()> {
        let mut release = self.release.subscribe();
        let update = offer(release.borrow_and_update().as_deref(), &client);
        send(output, Response::ClientUpdatesReady { update }).await?;
        let mut byte = [0];
        loop {
            tokio::select! {
                _ = input.read(&mut byte) => return Ok(()),
                result = release.changed() => result?,
            }
            let update = offer(release.borrow_and_update().as_deref(), &client);
            if let Some(update) = update {
                send(output, Response::UpdateAvailable { update }).await?;
            }
        }
    }

    pub(super) async fn send_artifact(
        &self,
        platform: Platform,
        sequence: u64,
        output: &mut (impl AsyncWrite + Unpin),
    ) -> Result<()> {
        let release =
            self.release.borrow().clone().filter(|release| {
                release.sequence() == sequence && release.offer(platform).is_some()
            });
        let Some(release) = release else {
            return send_download(
                output,
                error(
                    "client_update_unavailable",
                    "The requested client update is no longer available",
                ),
            )
            .await;
        };

        send_download(
            output,
            Response::ClientUpdateMetadata {
                metadata: release.metadata.clone(),
            },
        )
        .await?;
        let (sender, mut chunks) = mpsc::channel(2);
        let reader = tokio::task::spawn_blocking(move || -> Result<()> {
            let (file, size) = release.open_client(platform)?;
            let mut file = file.take(size.saturating_add(1));
            let mut remaining = size;
            let mut bytes = vec![0; 64 * 1024];
            loop {
                let count = file.read(&mut bytes).context("Reading the client artifact")?;
                if count == 0 {
                    ensure!(remaining == 0, "The client artifact ended before its signed size");
                    return Ok(());
                }
                remaining = remaining
                    .checked_sub(count as u64)
                    .context("The client artifact exceeds its signed size")?;
                if sender.blocking_send(STANDARD.encode(&bytes[..count])).is_err() {
                    return Ok(());
                }
            }
        });
        while let Some(data) = chunks.recv().await {
            send_download(output, Response::ClientUpdateChunk { data }).await?;
        }
        match reader.await.context("The client artifact reader stopped").and_then(|result| result) {
            Ok(()) => send_download(output, Response::ClientUpdateComplete).await,
            Err(err) => {
                eprintln!("fuzukue-server client artifact: {err:#}");
                send_download(
                    output,
                    error(
                        "client_update_unavailable",
                        "Could not read the client artifact",
                    ),
                )
                .await
            }
        }
    }
}

fn offer(release: Option<&ClientRelease>, client: &ClientIdentity) -> Option<ClientUpdate> {
    release?
        .offer(client.platform)
        .filter(|update| update.is_newer_than(client))
}
