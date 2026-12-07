//! Per-user, native file channel for promoted releases.

mod feed;
mod install;
mod release;
mod self_build;
mod serve_feed;

use anyhow::{bail, ensure, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
use fuzukue_server_protocol::signed_update::*;

fn read_bytes(path: &Path) -> Result<Vec<u8>> {
    let file = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    read_metadata(file).with_context(|| format!("read {}", path.display()))
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&read_bytes(path)?)
        .with_context(|| format!("invalid metadata at {}", path.display()))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("metadata path has no parent")?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    sync_directory(parent)
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    atomic_write(path, &serde_json::to_vec(value)?)
}

/// Run the native Toryo update subcommand.
pub fn run(args: &[std::ffi::OsString]) -> Result<()> {
    let Some((op, args)) = args.split_first() else {
        bail!("{USAGE}")
    };
    let path = |index: usize| Path::new(&args[index]);
    let string = |index: usize| args[index].to_str().context("argument must be UTF-8");
    let peer = |index: usize| -> Result<Option<(Role, Protocol)>> {
        if args.len() == index {
            return Ok(None);
        }
        Ok(Some((
            Role::parse(string(index)?)?,
            Protocol::parse(string(index + 1)?)?,
        )))
    };
    let toryos = |start| -> Result<Vec<Protocol>> {
        (start..args.len()).map(|index| Protocol::parse(string(index)?)).collect()
    };
    match (op.to_str(), args.len()) {
        (Some("self-build"), 1) => self_build_release(path(0)),
        #[cfg(windows)]
        (Some("self-build-worker"), 2) => self_build::windows_worker(path(0), path(1)),
        (Some("keygen"), 2) => release::keygen(path(0), path(1)),
        (Some("package"), 4) => release::package(path(0), string(1)?, path(2), path(3)),
        (Some("publish"), 7) => release::publish(
            path(0),
            path(1),
            path(2),
            path(3),
            string(4)?,
            string(5)?.parse()?,
            path(6),
        ),
        (Some("init"), 4) => install::init(path(0), path(1), path(2), string(3)?),
        (Some("check"), 3) => {
            let available = install::check(path(0), path(1), string(2)?)?;
            println!("{}", if available { "available" } else { "current" });
            Ok(())
        }
        #[cfg(windows)]
        (Some("start-windows"), 2..) => install::start_windows(path(0), path(1), &args[2..]),
        (Some("apply"), 3 | 5) => install::apply(path(0), path(1), string(2)?, peer(3)?),
        (Some("apply-apps"), 4..) => install::apply_apps(path(0), path(1), string(2)?, &toryos(3)?),
        (Some("apply-client"), 4) => install::apply_client(path(0), path(1), string(2)?, Protocol::parse(string(3)?)?),
        (Some("revert"), 1 | 3) => install::revert(path(0), peer(1)?),
        (Some("revert-apps"), 2..) => install::revert_apps(path(0), &toryos(1)?),
        (Some("revert-client"), 2) => install::revert_client(path(0), Protocol::parse(string(1)?)?),
        (Some("protocol"), 2) => {
            let value = install::protocol(path(0), Role::parse(string(1)?)?)?;
            println!("{}:{}:{}", value.current, value.min, value.max);
            Ok(())
        }
        #[cfg(target_os = "linux")]
        (Some("supervise"), 1) => install::supervise(path(0)),
        (Some("idle"), 1) => {
            let _lease = install::exclusive(path(0))?;
            Ok(())
        }
        (Some("status"), 1) => {
            println!("{}", serde_json::to_string(&status(path(0))?)?);
            Ok(())
        }
        (Some("run"), n) if n >= 2 => install::run(path(0), &args[1..]),
        (Some("launch-client"), n) if n >= 1 => install::launch_client(path(0), &args[1..]),
        (Some("follow-client"), 5..) => install::follow_client(path(0), path(1), string(2)?, Protocol::parse(string(3)?)?, &args[4..]),
        (Some("server-path"), 1) => {
            println!("{}", install::server_path(path(0))?.display());
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

/// Build and sign the current commit for the local release feed.
pub fn self_build_release(config: &Path) -> Result<()> {
    self_build::build(config)
}

/// Serve published update files over a dedicated loopback or Tailscale listener.
pub async fn serve_feed(args: &[std::ffi::OsString]) -> Result<()> {
    let [root, address] = args else { bail!("{USAGE}") };
    let address = address.to_str().context("invalid feed address")?.parse()?;
    serve_feed::serve(Path::new(root), address).await
}

/// Read the last committed local update state for protocol reporting.
pub fn status(root: &Path) -> Result<fuzukue_server_protocol::update::Status> {
    install::status(root)
}

const USAGE: &str = "usage: toryo update <command>
  self-build CONFIG
  self-build-worker SPOOL BUILD_MANAGEMENT (Windows)
  keygen PRIVATE PUBLIC
  package SOURCE REVISION BIN OUTPUT
  publish REPOSITORY FEED LINUX_PACKAGE WINDOWS_PACKAGE CHANNEL SEQUENCE PRIVATE
  serve-feed FEED LISTEN_ADDRESS
  init INSTALL FEED PUBLIC CHANNEL
  check INSTALL FEED CHANNEL
  start-windows INSTALL FALLBACK [SUPERVISOR_ARGUMENT ...] (Windows)
  apply INSTALL FEED CHANNEL [COMPONENT PEER_CURRENT:PEER_MIN:PEER_MAX]
  apply-apps INSTALL FEED CHANNEL TORYO_CURRENT:TORYO_MIN:TORYO_MAX [...]
  apply-client INSTALL FEED CHANNEL SERVER_CURRENT:SERVER_MIN:SERVER_MAX
  revert INSTALL [COMPONENT PEER_CURRENT:PEER_MIN:PEER_MAX]
  revert-apps INSTALL TORYO_CURRENT:TORYO_MIN:TORYO_MAX [...]
  revert-client INSTALL SERVER_CURRENT:SERVER_MIN:SERVER_MAX
  protocol INSTALL COMPONENT
  idle INSTALL
  status INSTALL
  run INSTALL COMMAND [ARGS...]
  supervise CONFIG (Linux)
  launch-client INSTALL [ARGS...]
  follow-client INSTALL FEED CHANNEL SERVER_CURRENT:SERVER_MIN:SERVER_MAX ADDRESS [ARGS...]
  server-path INSTALL";

pub struct ClientRelease {
    channel: Channel,
    release: Release,
    pub metadata: fuzukue_server_protocol::update::ClientUpdateMetadata,
    feed: std::path::PathBuf,
    root: std::path::PathBuf,
}

impl ClientRelease {
    pub fn read(feed: &Path, channel: &str, public_key: &Path) -> Result<Self> {
        release::client_release(feed, channel, &read_bytes(public_key)?)
    }

    pub fn sequence(&self) -> u64 {
        self.channel.sequence
    }

    pub fn offer(&self, platform: Platform) -> Option<fuzukue_server_protocol::update::ClientUpdate> {
        let artifact = self.release.client_artifact(platform)?;
        Some(fuzukue_server_protocol::update::ClientUpdate {
            platform,
            sequence: self.sequence(),
            revision: self.release.revision.clone(),
            location: artifact.path(&self.root).to_string_lossy().replace('\\', "/"),
            sha256: artifact.sha256.clone(),
        })
    }

    pub fn open_client(&self, platform: Platform) -> Result<(Box<dyn Read>, u64)> {
        let artifact = self.release.client_artifact(platform).context("No client artifact for this platform")?;
        Ok((feed::open_published(&self.feed, &artifact.path(&self.root))?, artifact.size))
    }
}
