use std::{
    ffi::OsString,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::DocumentLocator;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

#[derive(Deserialize)]
struct Root {
    toryo_id: String,
    root_id: String,
    path: PathBuf,
}

pub(super) struct DocumentPaths {
    state: PathBuf,
    roots: Vec<Root>,
}

impl DocumentPaths {
    pub(super) fn load() -> Result<Self> {
        let config = fuzukue_proto::compat::config_home()
            .map(|dir| dir.join("fuzukue/client/document-roots.json"));
        let mut roots: Vec<Root> = match config.as_deref().map(fs::read).transpose() {
            Ok(Some(bytes)) => serde_json::from_slice(&bytes).context("Reading document roots")?,
            Ok(None) => Vec::new(),
            Err(err) if err.kind() == ErrorKind::NotFound => Vec::new(),
            Err(err) => return Err(err).context("Reading document roots"),
        };
        for root in &mut roots {
            ensure!(
                root.path.is_absolute(),
                "Document roots must use absolute paths"
            );
            // Leave disconnected roots configured so a restore can report their location.
            if let Ok(path) = root.path.canonicalize() {
                root.path = path;
            }
        }
        roots.sort_by_key(|root| std::cmp::Reverse(root.path.components().count()));
        Ok(Self {
            state: fuzukue_proto::compat::state_home().join("fuzukue/client/document-paths"),
            roots,
        })
    }

    pub(super) fn register_path(&self, path: &Path) -> Result<DocumentLocator> {
        if let Some((root, relative)) = self.roots.iter().find_map(|root| {
            path.strip_prefix(&root.path)
                .ok()
                .map(|relative| (root, relative))
        }) {
            return Ok(DocumentLocator {
                toryo_id: root.toryo_id.clone(),
                root_id: root.root_id.clone(),
                relative_path: relative_name(relative)?,
            });
        }

        // A picker selection authorizes this file on this installation. Persist the
        // grant before registration so a committed tab can be opened after restart.
        let locator = DocumentLocator {
            toryo_id: self.local_owner()?,
            root_id: format!(
                "{:x}",
                Sha256::digest(
                    path.parent()
                        .context("Missing document directory")?
                        .as_os_str()
                        .as_encoded_bytes()
                )
            ),
            relative_path: relative_name(Path::new(
                path.file_name().context("Missing file name")?,
            ))?,
        };
        let mut file = tempfile::NamedTempFile::new_in(&self.state)?;
        serde_json::to_writer(file.as_file_mut(), path.as_os_str())?;
        file.persist(self.grant_path(&locator))?;
        Ok(locator)
    }

    pub(super) fn resolve(&self, locator: &DocumentLocator) -> Result<PathBuf> {
        if let Some(root) = self
            .roots
            .iter()
            .find(|root| root.toryo_id == locator.toryo_id && root.root_id == locator.root_id)
        {
            let relative = Path::new(&locator.relative_path);
            ensure!(
                relative_name(relative)? == locator.relative_path,
                "Invalid relative document path"
            );
            let path = root.path.join(relative).canonicalize()?;
            ensure!(
                path.starts_with(root.path.canonicalize()?),
                "Document leaves its authorized root"
            );
            return Ok(path);
        }

        let owner = fs::read_to_string(self.state.join("owner"))
            .context("This document has no configured local Toryo root")?;
        ensure!(
            owner == locator.toryo_id,
            "This document belongs to another Toryo"
        );
        let bytes = fs::read(self.grant_path(locator))
            .context("This document has no local file selection")?;
        let granted = PathBuf::from(serde_json::from_slice::<OsString>(&bytes)?);
        let path = granted
            .canonicalize()
            .with_context(|| format!("Opening {}", granted.display()))?;
        ensure!(
            path == granted,
            "The selected document now points to a different path"
        );
        Ok(path)
    }

    fn local_owner(&self) -> Result<String> {
        use std::io::Write as _;

        let path = self.state.join("owner");
        match fs::read_to_string(&path) {
            Ok(owner) => return Ok(owner),
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        fs::create_dir_all(&self.state)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.state)?;
        write!(file, "local-client-{:032x}", rand::random::<u128>())?;
        match file.persist_noclobber(&path) {
            Ok(_) => {}
            Err(err) if err.error.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err.error.into()),
        }
        Ok(fs::read_to_string(path)?)
    }

    fn grant_path(&self, locator: &DocumentLocator) -> PathBuf {
        let mut hash = Sha256::new();
        hash.update(locator.root_id.as_bytes());
        hash.update([0]);
        hash.update(locator.relative_path.as_bytes());
        self.state.join(format!("{:x}.json", hash.finalize()))
    }
}

fn relative_name(path: &Path) -> Result<String> {
    use std::path::Component;

    let mut parts = Vec::new();
    for component in path.components() {
        let Component::Normal(name) = component else {
            anyhow::bail!("Document path must stay within its authorized root");
        };
        let name = name.to_str().context("Document path must be UTF-8")?;
        ensure!(
            !name.contains(['\\', '\0']),
            "Unsupported character in document path"
        );
        parts.push(name);
    }
    ensure!(!parts.is_empty(), "Missing relative document path");
    Ok(parts.join("/"))
}
