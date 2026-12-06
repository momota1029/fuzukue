use serde::{Deserialize, Serialize};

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
