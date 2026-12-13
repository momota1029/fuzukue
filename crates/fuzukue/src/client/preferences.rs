use std::{fs, path::Path};

use serde::{de::DeserializeOwned, Serialize};

pub(super) fn load<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub(super) fn save(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    let directory = path.parent().expect("client preference directory");
    fs::create_dir_all(directory)?;
    let file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(file.as_file(), value)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}
