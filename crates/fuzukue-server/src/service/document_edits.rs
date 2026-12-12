use super::{
    document_renames::{rename_error, rename_pending},
    error, legacy_document_owner, missing_document, valid_locator, valid_request_id, Server,
};
use crate::{
    bridge::RemoteError,
    settings::Toryo,
    store::{document_renames::UNCONFIRMED, documents::DocumentOutcome, Store},
};
use fuzukue_server_protocol::{
    is_environment_path, preview_document_edit, valid_document_text, DocumentLocator, DocumentRoot,
    DocumentSnapshot, DocumentWriteOutcome, EnvironmentConnection, FileEntry, Request, Response,
};
use serde_json::json;

impl Server {
    pub(super) async fn document_request(&self, request: Request) -> Response {
        use fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT;
        match request {
            Request::ListEnvironments => Response::DocumentRoots {
                roots: self.settings.available_environments().await,
            },
            Request::ListEnvironmentFiles { toryo_id, path } => {
                let _paths = self.document_paths.read().await;
                let Some(route) = self.settings.host(&toryo_id) else {
                    return error("toryo_unavailable", "The selected Toryo is unavailable");
                };
                match list_at(&route, ENVIRONMENT_DOCUMENT_ROOT, &path).await {
                    Ok(entries) => registered_entries(&self.store, toryo_id, ENVIRONMENT_DOCUMENT_ROOT, path, entries),
                    Err(response) => response,
                }
            }
            Request::ResolveEnvironmentPath { toryo_id, path } => {
                let local_path = self.settings.host(&toryo_id)
                    .and_then(|route| local_environment_path(&route, &path));
                Response::EnvironmentPath { local_path }
            }
            Request::ListDocumentRoots => Response::DocumentRoots {
                roots: self.settings.workspaces().iter().map(|route| DocumentRoot {
                    toryo_id: route.host.clone(),
                    root_id: route.project_workspace.clone(),
                    name: route.name().into(),
                }).collect(),
            },
            Request::ListFiles { toryo_id, relative_path } => {
                let _paths = self.document_paths.read().await;
                let Some(route) = self.settings.host(&toryo_id) else {
                    return error("toryo_unavailable", "The selected Toryo is unavailable");
                };
                match list_folder(&route, &relative_path).await {
                    Ok(entries) => registered_entries(&self.store, toryo_id, &route.project_workspace, relative_path, entries),
                    Err(response) => response,
                }
            }
            Request::MigrateDocument { document_id, previous_locator, locator } => {
                let _paths = self.document_paths.read().await;
                if !valid_migration(&previous_locator, &locator) {
                    return error("invalid_request", "A legacy selection and canonical Toryo locator are required");
                }
                let Some(route) = self.settings.host(&locator.toryo_id)
                    .filter(|route| route.project_workspace == locator.root_id) else {
                    return error("toryo_unavailable", "The document's Toryo workspace is unavailable");
                };
                match list_folder(&route, parent_folder(&locator.relative_path)).await {
                    Ok(entries) => migrate_listed_document(&self.store, &document_id, &previous_locator, &locator, &entries),
                    Err(response) => response,
                }
            }
            Request::RenameDocument { document_id, operation_id, destination, expected_revision } => {
                self.rename_document(&document_id, &operation_id, &destination, &expected_revision).await
            }
            Request::ReadFileChunk { document_id, offset } => {
                match self.read_file_chunk(&document_id, offset).await {
                    Ok(chunk) => Response::FileChunk { document_id, chunk },
                    Err(response) => response,
                }
            }
            Request::ReadDocument { document_id } => match self.read_document(&document_id).await {
                Ok(snapshot) => Response::DocumentRead {
                    document_id,
                    snapshot,
                },
                Err(response) => response,
            },
            Request::PreviewDocumentEdit {
                document_id,
                base,
                proposal,
            } => {
                if proposal.base_revision != base.revision
                    || !base.is_valid()
                    || !valid_document_text(&proposal.text)
                {
                    return error(
                        "invalid_document_edit",
                        "The proposal must match the base revision",
                    );
                }
                let current = match self.read_document(&document_id).await {
                    Ok(current) => current,
                    Err(response) => return response,
                };
                match preview_document_edit(&base, &proposal, &current) {
                    Some(preview) => Response::DocumentEditPreview {
                        document_id,
                        preview,
                    },
                    None => error(
                        "toryo_unavailable",
                        "Toryo returned an invalid document snapshot",
                    ),
                }
            }
            Request::WriteDocument {
                document_id,
                operation_id,
                expected_revision,
                text,
            } => {
                if !valid_request_id(&operation_id) || !valid_document_text(&text) {
                    return error("invalid_document_edit", "Invalid document save ID or text");
                }
                match self
                    .write_document(&document_id, expected_revision, text)
                    .await
                {
                    Ok(outcome) => Response::DocumentWrite {
                        document_id,
                        operation_id,
                        outcome,
                    },
                    Err(response) => response,
                }
            }
            _ => unreachable!("document content requests only"),
        }
    }

    fn document_route(&self, id: &str) -> Result<(DocumentLocator, Toryo), Response> {
        match self.store.unresolved_document_rename(id)
            .map_err(|_| error("storage", "Conversation storage is unavailable"))?
            .as_deref()
        {
            Some(UNCONFIRMED) => return Err(rename_error(UNCONFIRMED)),
            Some(_) => return Err(rename_pending()),
            None => {}
        }
        let document = self
            .store
            .document(id)
            .map_err(|_| error("storage", "Conversation storage is unavailable"))?
            .ok_or_else(missing_document)?;
        let locator = document.locator;
        let route = self
            .settings
            .host(&locator.toryo_id)
            .ok_or_else(|| error("toryo_unavailable", "The document's Toryo is unavailable"))?;
        Ok((locator, route))
    }

    pub(super) async fn read_file_chunk(&self, id: &str, offset: u64) -> Result<fuzukue_server_protocol::FileChunk, Response> {
        let _paths = self.document_paths.read().await;
        let (locator, route) = self.document_route(id)?;
        let value = route.agent(json!({
            "op": "read_file_chunk", "workspace": locator.root_id,
            "relative_path": locator.relative_path, "offset": offset,
        }), "file_chunk").await.map_err(|cause| {
            match cause.downcast_ref::<RemoteError>().map(RemoteError::kind) {
                Some("DocumentTooLarge") => file_too_large(),
                _ => error("toryo_unavailable", "Toryo could not read the file"),
            }
        })?;
        serde_json::from_value(value).map_err(|_| error("toryo_unavailable", "Toryo returned an invalid file chunk"))
    }

    pub(super) async fn read_document(&self, id: &str) -> Result<DocumentSnapshot, Response> {
        let _paths = self.document_paths.read().await;
        let (locator, route) = self.document_route(id)?;
        let snapshot = route
            .agent(
                json!({
                    "op": "read_document",
                    "workspace": locator.root_id,
                    "relative_path": locator.relative_path,
                }),
                "document_snapshot",
            )
            .await
            .map_err(
                |cause| match cause.downcast_ref::<RemoteError>().map(RemoteError::kind) {
                    Some("NotFound") => {
                        error("not_found", "The document or its Toryo root is missing")
                    }
                    Some("Forbidden" | "OutsideWorkspace") => {
                        error("forbidden", "Toryo denied access to the document")
                    }
                    Some("DocumentTooLarge") => file_too_large(),
                    Some("InvalidInput") => error(
                        "document_unavailable",
                        "Toryo does not support reading this document",
                    ),
                    _ => error("toryo_unavailable", "Toryo could not read the document"),
                },
            )?;
        serde_json::from_value::<DocumentSnapshot>(snapshot)
            .ok()
            .filter(DocumentSnapshot::is_valid)
            .ok_or_else(|| {
                error(
                    "toryo_unavailable",
                    "Toryo returned an invalid document snapshot",
                )
            })
    }

    async fn write_document(
        &self,
        id: &str,
        expected_revision: String,
        text: String,
    ) -> Result<DocumentWriteOutcome, Response> {
        let _paths = self.document_paths.read().await;
        let (locator, route) = self.document_route(id)?;
        let outcome = route
            .command(
                json!({
                    "op": "write_document",
                    "workspace": locator.root_id,
                    "relative_path": locator.relative_path,
                    "expected_revision": expected_revision,
                    "text": text,
                }),
                "document_write",
            )
            .await
            .map_err(
                |cause| match cause.downcast_ref::<RemoteError>().map(RemoteError::kind) {
                    Some("NotFound") => {
                        error("not_found", "The document or its Toryo root is missing")
                    }
                    Some("Forbidden" | "OutsideWorkspace") => {
                        error("forbidden", "Toryo denied access to the document")
                    }
                    Some("DocumentWriteUnavailable" | "InvalidInput") => error(
                        "document_write_unavailable",
                        "Toryo does not support recoverable saves for this document",
                    ),
                    _ => save_unconfirmed(),
                },
            )?;
        serde_json::from_value(outcome).map_err(|_| save_unconfirmed())
    }
}

fn local_environment_path(route: &Toryo, path: &str) -> Option<String> {
    if !is_environment_path(path) {
        return None;
    }
    let distro = match &route.connection {
        Some(EnvironmentConnection::Address { .. }) => return None,
        Some(EnvironmentConnection::Wsl { distro, .. }) if cfg!(windows) => Some(distro.as_str()),
        Some(EnvironmentConnection::Wsl { .. }) => return None,
        None if cfg!(windows) && route.management_directory.is_none() => Some(route.distro.as_str()),
        _ => None,
    };
    if let Some(distro) = distro {
        let unix = path.strip_prefix('/')?;
        if distro.is_empty() || distro.contains(['/', '\\']) || unix.contains('\\') {
            return None;
        }
        return Some(format!(r"\\wsl.localhost\{distro}\{}", unix.replace('/', "\\")));
    }
    std::path::Path::new(path).is_absolute().then(|| {
        if cfg!(windows) { path.replace('/', "\\") } else { path.to_owned() }
    })
}

async fn list_folder(route: &Toryo, relative_path: &str) -> Result<Vec<FileEntry>, Response> {
    list_at(route, &route.project_workspace, relative_path).await
}

async fn list_at(route: &Toryo, workspace: &str, relative_path: &str) -> Result<Vec<FileEntry>, Response> {
    let value = route.agent(json!({
        "op": "list_files", "workspace": workspace, "relative_path": relative_path,
    }), "file_entries").await.map_err(|_| {
        error("toryo_unavailable", "Toryo could not list this folder")
    })?;
    serde_json::from_value(value).map_err(|_| {
        error("toryo_unavailable", "Toryo returned an invalid folder listing")
    })
}

pub(super) fn parent_folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

pub(super) fn valid_migration(previous: &DocumentLocator, locator: &DocumentLocator) -> bool {
    legacy_document_owner(&previous.toryo_id)
        && valid_locator(previous)
        && valid_locator(locator)
        && locator.relative_path.rsplit('/').next() == Some(previous.relative_path.as_str())
}

pub(super) fn migrate_listed_document(
    store: &Store,
    id: &str,
    previous: &DocumentLocator,
    locator: &DocumentLocator,
    entries: &[FileEntry],
) -> Response {
    if !entries.iter().any(|entry| !entry.is_directory && entry.relative_path == locator.relative_path) {
        return error("not_found", "The selected file is missing from its Toryo workspace");
    }
    match store.migrate_document(id, previous, locator) {
        Ok(DocumentOutcome::Accepted(document)) => Response::Document { document },
        Ok(DocumentOutcome::MissingDocument) => missing_document(),
        Ok(DocumentOutcome::RequestConflict) => error(
            "document_identity_conflict",
            "The legacy selection changed or a different document already owns this Toryo path",
        ),
        Ok(DocumentOutcome::RenamePending) => rename_pending(),
        _ => error("storage", "Could not migrate the document"),
    }
}

pub(super) fn registered_entries(
    store: &Store,
    toryo_id: String,
    root_id: &str,
    relative_path: String,
    mut entries: Vec<FileEntry>,
) -> Response {
    for entry in &mut entries {
        if !entry.is_directory {
            let locator = DocumentLocator {
                toryo_id: toryo_id.clone(),
                root_id: root_id.into(),
                relative_path: entry.relative_path.clone(),
            };
            match store.register_document(&locator, &entry.name, None) {
                Ok(DocumentOutcome::Accepted(document)) => entry.document_id = Some(document.id),
                Ok(DocumentOutcome::RenamePending) => entry.document_id = None,
                _ => return error("storage", "Could not register a document"),
            }
        }
    }
    Response::FileEntries { toryo_id, relative_path, entries }
}

fn file_too_large() -> Response {
    error("file_too_large", "The file exceeds the read limit")
}

fn save_unconfirmed() -> Response {
    error(
        "toryo_unavailable",
        "Toryo could not confirm the save. Reload the document and check for a .fuzukue-recovery- directory beside it before retrying.",
    )
}
