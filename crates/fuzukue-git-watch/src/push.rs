//! Read the legacy integration branch for Git Watch status.
use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Integration {
    #[serde(rename = "repo")]
    _repo: PathBuf,
    #[serde(rename = "destination")]
    _destination: String,
    pub branch: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    integration: Option<Integration>,
}

pub(crate) fn integration(root: &Path) -> Result<Option<Integration>> {
    match std::fs::read_to_string(root.join("config.toml")) {
        Ok(text) => Ok(toml::from_str::<Settings>(&text)
            .context("Invalid Git watcher configuration")?
            .integration),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}
