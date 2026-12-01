use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

pub(crate) struct FrontContext {
    transport: InProcessTransport,
}

pub(crate) struct FolderContext {
    id: String,
    pub(crate) root: PathBuf,
    pub(crate) git_lock: Mutex<()>,
    pub(crate) lsp: crate::lsp::Manager,
    pub(crate) deck_view: crate::cards::browse::Cache,
}

struct InProcessTransport {
    folder: Arc<FolderContext>,
}

impl FrontContext {
    pub(crate) fn new(workspace_id: &str, root: &Path) -> Self {
        let mut id = Sha256::new();
        id.update(b"fuzukue:folder:v1:");
        id.update(workspace_id.as_bytes());
        Self {
            transport: InProcessTransport {
                folder: Arc::new(FolderContext {
                    id: format!("{:x}", id.finalize()),
                    root: root.to_owned(),
                    git_lock: Mutex::new(()),
                    lsp: crate::lsp::Manager::new(root),
                    deck_view: Default::default(),
                }),
            },
        }
    }

    pub(crate) fn resolve(&self, folder: Option<&str>) -> Result<&Arc<FolderContext>> {
        self.transport.resolve(folder)
    }

    pub(crate) fn default_folder(&self) -> &FolderContext {
        &self.transport.folder
    }
}

impl InProcessTransport {
    fn resolve(&self, folder: Option<&str>) -> Result<&Arc<FolderContext>> {
        ensure!(folder.is_none_or(|id| id == self.folder.id()), "Unknown work folder");
        Ok(&self.folder)
    }
}

impl FolderContext {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
}
