use serde::{Deserialize, Serialize};
use std::net::IpAddr;

/// A separate listener for an opted-in Dogfood supervisor.
pub mod operator {
    use super::*;

    pub const REQUEST_FILE: &str = "remote-update.request";
    pub const RESULT_FILE: &str = "remote-update-result.json";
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

/// Keep an opted-in managed process leased even if its launcher exits early.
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
