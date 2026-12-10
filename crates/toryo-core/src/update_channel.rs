//! Per-user, native file channel for promoted releases.

#[cfg(any(test, feature = "developer-release"))]
#[path = "../../../tools/self-release/lib.rs"]
pub mod developer;
mod feed;
pub mod handoff;
mod install;
mod release;
mod serve_feed;

pub use install::{previous_updater, HandoffInstallation, StagedApply};

use anyhow::{bail, ensure, Context, Result};
use fuzukue_server_protocol::signed_update::*;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

fn read_bytes(path: &Path) -> Result<Vec<u8>> {
    let file = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    read_metadata(file).with_context(|| format!("read {}", path.display()))
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&read_bytes(path)?)
        .with_context(|| format!("invalid metadata at {}", path.display()))
}

fn stage_write(path: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile> {
    let parent = path.parent().context("metadata path has no parent")?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

#[cfg(not(windows))]
fn commit_write(stage: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    stage.persist(path)?;
    sync_directory(path.parent().context("metadata path has no parent")?)
}

#[cfg(windows)]
fn commit_write(stage: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let (file, transient) = stage.into_parts();
    drop(file);
    let parent = path.parent().context("metadata path has no parent")?;
    let file_name = path.file_name().context("metadata path has no filename")?;
    let destination = fs::canonicalize(parent)?.join(file_name);
    let source = fs::canonicalize(&transient)?;
    let wide = |path: &Path| {
        path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>()
    };
    let source = wide(&source);
    let destination = wide(&destination);
    // Both buffers are terminated and remain valid until the call returns. Omitting
    // COPY_ALLOWED keeps this an atomic rename within the staging filesystem.
    let replaced = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if replaced == 0 {
        return Err(std::io::Error::last_os_error()).context("make update metadata durable");
    }
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let stage = stage_write(path, bytes)?;
    #[cfg(test)]
    state_write_interrupt::at_boundary(path, false);
    commit_write(stage, path)?;
    #[cfg(test)]
    state_write_interrupt::at_boundary(path, true);
    Ok(())
}

#[cfg(test)]
mod state_write_interrupt {
    use super::*;
    use std::cell::Cell;

    pub(super) const EXIT_CODE: i32 = 86;

    thread_local! {
        pub(super) static CUT: Cell<Option<(usize, bool)>> = const { Cell::new(None) };
    }

    pub(super) fn at_boundary(path: &Path, committed: bool) {
        if path
            .file_name()
            .is_none_or(|name| name != "state.json" && name != "handoff-v1.json")
        {
            return;
        }
        CUT.with(|cut| {
            if let Some((remaining, after_commit)) = cut.get() {
                if committed == after_commit {
                    if remaining == 0 {
                        std::process::exit(EXIT_CODE);
                    }
                    cut.set(Some((remaining - 1, after_commit)));
                }
            }
        });
    }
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
        (start..args.len())
            .map(|index| Protocol::parse(string(index)?))
            .collect()
    };
    match (op.to_str(), args.len()) {
        (Some("init"), 2) => install::init(
            path(0),
            Path::new(fuzukue_server_protocol::update::DEFAULT_FEED),
            path(1),
            fuzukue_server_protocol::update::DEFAULT_CHANNEL,
        ),
        (Some("init"), 4) => install::init(path(0), path(1), path(2), string(3)?),
        (Some("check"), 3) => {
            let available = install::check(path(0), path(1), string(2)?)?;
            println!("{}", if available { "available" } else { "current" });
            Ok(())
        }
        (Some("check-sequence"), 3) => {
            if let Some(sequence) = install::available_sequence(path(0), path(1), string(2)?)? {
                println!("{sequence}");
            }
            Ok(())
        }
        #[cfg(windows)]
        (Some("start-windows"), 2..) => install::start_windows(path(0), path(1), &args[2..]),
        (Some("apply"), 3 | 5) => install::apply(path(0), path(1), string(2)?, peer(3)?),
        (Some("apply-apps"), 4..) => install::apply_apps(path(0), path(1), string(2)?, &toryos(3)?),
        (Some("apply-client"), 4) => {
            install::apply_client(path(0), path(1), string(2)?, Protocol::parse(string(3)?)?)
        }
        (Some("revert"), 1 | 3) => install::revert(path(0), peer(1)?),
        (Some("revert-apps"), 2..) => install::revert_apps(path(0), &toryos(1)?),
        (Some("revert-client"), 2) => install::revert_client(path(0), Protocol::parse(string(1)?)?),
        (Some("protocol"), 2) => {
            let value = install::protocol(path(0), Role::parse(string(1)?)?)?;
            println!("{}:{}:{}", value.current, value.min, value.max);
            Ok(())
        }
        #[cfg(target_os = "linux")]
        (Some("handoff-participant"), 1) => handoff::serve_participant(path(0)),
        #[cfg(target_os = "linux")]
        (Some("handoff-worker"), 6) => handoff::linux_worker::run(path(0), string(1)?, string(2)?, string(3)?, string(4)?, string(5)?),
        #[cfg(target_os = "linux")]
        (Some("handoff-enroll"), 4) => {
            HandoffInstallation::lock(path(0))?.enroll_linux(string(1)?, string(2)?, string(3)?)
        }
        #[cfg(target_os = "linux")]
        (Some("handoff-stage"), 2 | 4) => {
            let root = path(0);
            let installation = HandoffInstallation::lock(root)?;
            let identity = root.join("handoff-install-id");
            handoff::store::check_file(&identity)?;
            ensure!(read_bytes(&identity)? == string(1)?.as_bytes(), "WSL installation identity mismatch");
            match args.len() {
                4 => println!("{}", serde_json::to_string(&installation.stage_apply(path(2), string(3)?.parse()?)?)?),
                _ => println!("{}", serde_json::to_string(&installation.stage_previous()?)?),
            }
            Ok(())
        }
        #[cfg(target_os = "linux")]
        (Some("handoff-prune"), 3) => {
            let root = path(0);
            let installation = HandoffInstallation::lock(root)?;
            let identity = root.join("handoff-install-id");
            handoff::store::check_file(&identity)?;
            ensure!(read_bytes(&identity)? == string(1)?.as_bytes(), "WSL installation identity mismatch");
            installation.prune_committed(string(2)?, handoff::Host::Wsl)?;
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
        (Some("follow-client"), 5..) => install::follow_client(
            path(0),
            path(1),
            string(2)?,
            Protocol::parse(string(3)?)?,
            &args[4..],
        ),
        (Some("server-path"), 1) => {
            println!("{}", install::server_path(path(0))?.display());
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

/// Serve published update files over a dedicated loopback or Tailscale listener.
pub async fn serve_feed(args: &[std::ffi::OsString]) -> Result<()> {
    let [root, address] = args else {
        bail!("{USAGE}")
    };
    let address = address.to_str().context("invalid feed address")?.parse()?;
    serve_feed::serve(Path::new(root), address).await
}

/// Resolve the installed source, preferring the native Dogfood feed once published.
pub fn installed_feed(install: &Path, channel: &str) -> std::path::PathBuf {
    use fuzukue_server_protocol::update::{
        DEFAULT_CHANNEL, DEFAULT_FEED, FEED_SOURCE_FILE, LOCAL_FEED_DIR,
    };

    let local = install.with_file_name(LOCAL_FEED_DIR);
    if channel == "dogfood"
        && release::channel_path(&local, channel).is_ok_and(|path| path.exists())
    {
        return local;
    }
    if let Ok(source) = fs::read_to_string(install.join(FEED_SOURCE_FILE)) {
        return source.into();
    }
    if channel == DEFAULT_CHANNEL {
        DEFAULT_FEED.into()
    } else {
        local
    }
}

/// Read the last committed local update state for protocol reporting.
pub fn status(root: &Path) -> Result<fuzukue_server_protocol::update::Status> {
    install::status(root)
}

const USAGE: &str = "usage: toryo update <command>
  serve-feed FEED LISTEN_ADDRESS
  init INSTALL PUBLIC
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

#[cfg(test)]
mod tests {
    use super::{run, USAGE};
    use std::ffi::OsString;

    #[test]
    fn product_cli_rejects_development_release_commands() {
        for (command, operands) in [("build", 1), ("keygen", 2), ("package", 4), ("publish", 7)] {
            let mut arguments = vec![OsString::from(command)];
            arguments.resize_with(operands + 1, OsString::new);
            let error = run(&arguments).unwrap_err();
            assert_eq!(error.to_string(), USAGE, "{command}");
        }
    }
}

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

    pub fn offer(
        &self,
        platform: Platform,
    ) -> Option<fuzukue_server_protocol::update::ClientUpdate> {
        let artifact = self.release.client_artifact(platform)?;
        Some(fuzukue_server_protocol::update::ClientUpdate {
            platform,
            sequence: self.sequence(),
            revision: self.release.revision.clone(),
            location: artifact
                .path(&self.root)
                .to_string_lossy()
                .replace('\\', "/"),
            sha256: artifact.sha256.clone(),
        })
    }

    pub fn open_client(&self, platform: Platform) -> Result<(Box<dyn Read>, u64)> {
        let artifact = self
            .release
            .client_artifact(platform)
            .context("No client artifact for this platform")?;
        Ok((
            feed::open_published(&self.feed, &artifact.path(&self.root))?,
            artifact.size,
        ))
    }
}
