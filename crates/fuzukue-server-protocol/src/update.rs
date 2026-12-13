use serde::{Deserialize, Serialize};
use std::net::IpAddr;

/// A separate listener for an opted-in Dogfood supervisor.
pub mod operator {
    use super::*;

    pub const REQUEST_FILE: &str = "remote-update.request";
    pub const RESULT_FILE: &str = "remote-update-result.json";
    pub const STARTUP_FILE: &str = "update-startup.json";
    pub const MAX_FRAME: u64 = 1024;

    #[derive(Clone, Copy, Debug, Deserialize, Serialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Request {
        ApplyUpdate,
        UpdateStatus,
    }

    #[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
    #[serde(rename_all = "snake_case")]
    pub enum State {
        Idle,
        WaitingForIdle,
        Completed,
        Busy,
        Failed,
        Interrupted,
    }

    pub fn is_tailscale(address: IpAddr) -> bool {
        match address {
            IpAddr::V4(address) => {
                let [first, second, ..] = address.octets();
                first == 100 && (64..128).contains(&second)
            }
            IpAddr::V6(address) => address.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
        }
    }

    pub fn permits(listener: IpAddr, peer: IpAddr) -> bool {
        (listener.is_loopback() && peer.is_loopback())
            || (is_tailscale(listener) && is_tailscale(peer))
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Status {
    pub platform: String,
    pub channel: String,
    pub sequence: u64,
    pub phase: Phase,
    pub detail: Option<String>,
    pub components: Vec<Component>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Ready,
    Busy,
    Switching,
    Failed,
    Reverted,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Component {
    pub name: String,
    pub current: String,
    pub previous: Option<String>,
}

/// The signed public release source used by an ordinary installation.
pub const DEFAULT_FEED: &str = "github:momota1029/fuzukue";
pub const DEFAULT_CHANNEL: &str = "stable";

/// Locator for the release source selected at installation time.
pub const FEED_SOURCE_FILE: &str = "update-feed-source";

/// Feed directory beside each managed installation.
pub const LOCAL_FEED_DIR: &str = "update-feed";

/// Commit embedded by the native release build.
pub const BUILD_ID: &str = match option_env!("FUZUKUE_CLIENT_BUILD_ID") {
    Some(id) => id,
    None => "development",
};

/// Hold the managed installation lease for the lifetime of the process.
pub fn runtime_lease() -> std::io::Result<Option<std::fs::File>> {
    let Some(root) = std::env::var_os("FUZUKUE_UPDATE_INSTALL") else {
        return Ok(None);
    };
    let file = std::fs::File::options()
        .read(true)
        .write(true)
        .open(std::path::PathBuf::from(root).join("installation.lock"))?;
    file.lock_shared()?;
    Ok(Some(file))
}

/// Remove obsolete revision directories after committing the installed state.
pub fn prune_installed_versions(
    install: &std::path::Path,
    keep: impl Fn(&str) -> bool,
) -> std::io::Result<()> {
    use std::{fs, io};

    let versions = match fs::read_dir(install.join("versions")) {
        Ok(versions) => versions,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in versions {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(|name| {
            signed_update::revision(name).is_ok() && !keep(name)
        }) && entry.file_type()?.is_dir()
        {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

use crate::signed_update::{self, Channel, Platform, Release};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ClientIdentity {
    pub platform: Platform,
    pub sequence: u64,
    pub revision: String,
    pub build_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ClientUpdate {
    pub platform: Platform,
    pub sequence: u64,
    pub revision: String,
    pub location: String,
    pub sha256: String,
}

impl ClientUpdate {
    pub fn is_newer_than(&self, client: &ClientIdentity) -> bool {
        self.platform == client.platform
            && self.sequence > client.sequence
            && self.revision != client.revision
            && self.revision != client.build_id
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ClientUpdateMetadata {
    pub channel: String,
    pub release: String,
}

impl ClientUpdateMetadata {
    pub fn verify(&self, channel: &str, key: &[u8]) -> anyhow::Result<(Channel, Release)> {
        let channel = signed_update::verify_channel(self.channel.as_bytes(), channel, key)?;
        let release = signed_update::verify_release(self.release.as_bytes(), &channel)?;
        Ok((channel, release))
    }
}


/// Short-lived hint for the distribution launcher. A stale hint cannot
/// authorize replacement: shutdown and exclusive leases are still required.
pub fn report_idle(path: &std::path::Path, idle: impl FnOnce() -> bool) {
    if path.with_file_name("github-ready.json").is_file() && idle() {
        let _ = std::fs::write(path, std::process::id().to_string());
    } else if path.exists() {
        let _ = std::fs::remove_file(path);
    }
}
