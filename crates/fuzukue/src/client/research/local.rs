// Local drafts and uncertain sends are private to this client profile and destination.
use super::model::Post;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Draft {
    pub id: String,
    pub revision: u64,
    pub text: String,
    pub points: String,
    // None means an older draft which did not track references. Preserve
    // the base revision's links even when the first edit is made offline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<Vec<fuzukue_server_protocol::source_reference::SourceReference>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<super::sources::ReviewLink>,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Local {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<super::notebook::Note>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<super::take_break::Draft>,
    pub draft: Option<Draft>,
    pub pending: BTreeMap<String, Post>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<super::sources::ReviewLink>,
}

pub(super) struct Storage {
    path: PathBuf,
    saved: Option<Local>,
}

impl Storage {
    pub fn open(root: &Path, address: SocketAddr, thread: &str) -> (Self, Local) {
        let key = Sha256::digest(format!("{address}\n{thread}"));
        let path = root.join("research-desk").join(format!("{key:x}.json"));
        Self::at(path)
    }

    pub fn break_chat(root: &Path, address: SocketAddr, thread: &str) -> (Self, Local) {
        let key = Sha256::digest(format!("{address}\n{thread}"));
        Self::at(root.join("research-desk").join(format!("break-{key:x}.json")))
    }

    pub fn notebook(root: &Path, address: SocketAddr) -> (Self, Local) {
        let key = Sha256::digest(address.to_string());
        Self::at(
            root.join("research-desk")
                .join(format!("questions-{key:x}.json")),
        )
    }

    fn at(path: PathBuf) -> (Self, Local) {
        let saved = Self::read(&path).ok();
        let local = saved.clone().unwrap_or_default();
        (Self { path, saved }, local)
    }

    fn read(path: &Path) -> Result<Local> {
        match fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Local::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&mut self, local: &Local) -> Result<()> {
        fs::create_dir_all(self.path.parent().unwrap())?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.path.with_extension("lock"))?;
        lock.try_lock()?;
        ensure!(
            self.saved.as_ref() == Some(&Self::read(&self.path)?),
            "Concurrent draft edit"
        );
        if self.saved.as_ref() != Some(local) {
            crate::preferences::save(&self.path, local)?;
            self.saved = Some(local.clone());
        }
        Ok(())
    }

    pub fn unreadable(&self) -> bool {
        self.saved.is_none()
    }
}
