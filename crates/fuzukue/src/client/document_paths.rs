use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    io::ErrorKind,
    net::SocketAddr,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{DocumentLocator, DocumentRoot, Request, Response};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use super::{document_browser::document_roots, unexpected, wire};

#[derive(Clone, Deserialize)]
struct Root {
    toryo_id: String,
    root_id: String,
    path: PathBuf,
}

#[derive(Clone)]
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

    pub(super) fn locate(
        &self,
        path: &Path,
        available: &[DocumentRoot],
    ) -> Result<DocumentLocator> {
        let mut matches = self.roots.iter().filter_map(|root| {
            let relative = path.strip_prefix(&root.path).ok()?;
            let available = available.iter().any(|entry| {
                entry.toryo_id == root.toryo_id && entry.root_id == root.root_id
            });
            (available && !relative.as_os_str().is_empty()).then_some((root, relative))
        });
        let (root, relative) = matches.next().with_context(|| {
            format!("{} is outside the configured Toryo folders", path.display())
        })?;
        ensure!(
            !matches.any(|(other, _)| other.path == root.path
                && (other.toryo_id != root.toryo_id || other.root_id != root.root_id)),
            "{} matches multiple configured Toryo workspaces",
            path.display()
        );
        Ok(DocumentLocator {
            toryo_id: root.toryo_id.clone(),
            root_id: root.root_id.clone(),
            relative_path: relative_name(relative)?,
        })
    }

    pub(super) fn resolve(&self, locator: &DocumentLocator) -> Result<PathBuf> {
        self.resolve_path(locator, true)
    }

    pub(super) fn previous_path(&self, locator: &DocumentLocator) -> Result<PathBuf> {
        self.resolve_path(locator, false)
    }

    fn resolve_path(&self, locator: &DocumentLocator, exists: bool) -> Result<PathBuf> {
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
            let joined = root.path.join(relative);
            let path = if exists {
                joined.canonicalize()?
            } else {
                joined.parent().context("Missing document folder")?.canonicalize()?
                    .join(relative.file_name().context("Missing document name")?)
            };
            ensure!(
                path.starts_with(root.path.canonicalize()?),
                "Document leaves its authorized root"
            );
            return Ok(path);
        }

        if locator.toryo_id.starts_with("local-client-") {
            anyhow::bail!(
                "This saved selection needs a configured Toryo folder before it can be migrated"
            );
        }
        anyhow::bail!(
            "No local folder is configured for Toryo {} / {}",
            locator.toryo_id,
            locator.root_id
        )
    }

    pub(super) fn legacy_owner(&self) -> Result<Option<String>> {
        match fs::read_to_string(self.state.join("owner")) {
            Ok(owner) => Ok(Some(owner)),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err).context("Reading legacy document owner"),
        }
    }

    pub(super) fn legacy_path(&self, locator: &DocumentLocator) -> Result<PathBuf> {
        // Grants from the old client are consumed only as migration input.
        let bytes = fs::read(self.grant_path(locator))
            .context("The legacy document selection is missing")?;
        let granted = PathBuf::from(serde_json::from_slice::<OsString>(&bytes)?);
        let path = granted
            .canonicalize()
            .with_context(|| format!("Opening {}", granted.display()))?;
        let directory = path.parent().context("Missing document directory")?;
        let name = Path::new(path.file_name().context("Missing file name")?);
        ensure!(
            path == granted
                && path.is_file()
                && locator.root_id
                    == format!(
                        "{:x}",
                        Sha256::digest(directory.as_os_str().as_encoded_bytes())
                    )
                && locator.relative_path == relative_name(name)?,
            "The legacy document selection no longer matches the saved file"
        );
        Ok(path)
    }

    fn grant_path(&self, locator: &DocumentLocator) -> PathBuf {
        let mut hash = Sha256::new();
        hash.update(locator.root_id.as_bytes());
        hash.update([0]);
        hash.update(locator.relative_path.as_bytes());
        self.state.join(format!("{:x}.json", hash.finalize()))
    }

    pub(super) async fn migrate_tabs(
        &self,
        address: SocketAddr,
    ) -> Result<HashMap<String, String>> {
        let mut errors = HashMap::new();
        let Some(toryo_id) = self.legacy_owner()? else {
            return Ok(errors);
        };
        let documents =
            match wire::command(address, &Request::ListLegacyTabDocuments { toryo_id }).await? {
                Response::LegacyTabDocuments { documents } => documents,
                response => return Err(unexpected(response)),
            };
        if documents.is_empty() {
            return Ok(errors);
        }
        let roots = document_roots(address).await?;
        for document in documents {
            let migrated = async {
                let path = self.legacy_path(&document.locator)?;
                let locator = self.locate(&path, &roots)?;
                let request = Request::MigrateDocument {
                    document_id: document.id.clone(),
                    previous_locator: document.locator,
                    locator,
                };
                match wire::command(address, &request).await? {
                    Response::Document { document: migrated } if migrated.id == document.id => {
                        Ok(())
                    }
                    response => Err(unexpected(response)),
                }
            }
            .await;
            if let Err(error) = migrated {
                errors.insert(document.id, format!("{error:#}"));
            }
        }
        Ok(errors)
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
