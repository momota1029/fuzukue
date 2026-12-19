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
use toryo_core::{local::AgentCall, WorkspaceId};

#[derive(Default)]
pub(super) struct RevisionWatch {
    locator: Option<DocumentLocator>,
    stream: Option<crate::bridge::Session>,
}

impl Server {
    pub(super) async fn document_request(&self, request: Request) -> Response {
        use fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT;
        match request {
            Request::CreateFile { toryo_id, reference, dir, name } => {
                self.create_file(toryo_id, reference, dir, name).await
            }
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
            Request::ReadDocumentRange { document_id, offset, length, revision } => {
                match self.read_document_range(&document_id, offset, length, revision.as_deref()).await {
                    Ok(chunk) => Response::DocumentRangeRead { document_id, chunk },
                    Err(response) => response,
                }
            }
            Request::ReadPdfBatch { document_id, revision, first, last } => {
                self.writing_query(&document_id, "pdf_pages", |workspace, relative_path| {
                    AgentCall::ReadPdfBatch {
                        workspace, relative_path, revision: revision.clone(), first, last,
                    }
                }).await.map(|pages| Response::PdfBatch {
                    document_id, revision, first, pages,
                }).unwrap_or_else(|error| error)
            }
            Request::ReadFileChunk { document_id, offset } => {
                match self.read_file_chunk(&document_id, offset).await {
                    Ok(chunk) => Response::FileChunk { document_id, chunk },
                    Err(response) => response,
                }
            }
            Request::LocatePdf { document, manuscript, pdf_revision, page, x, y } => self
                .writing_query_with_source(&document, manuscript, "pdf_source_location", |workspace, relative_path, manuscript| {
                    AgentCall::LocatePdf { workspace, relative_path, manuscript, pdf_revision, page, x, y }
                })
                .await.map(Response::PdfSourceLocation).unwrap_or_else(|error| error),
            Request::LocateSourceInPdf { document, manuscript, pdf_revision, file, line, column } => self
                .writing_query_with_source(&document, manuscript, "source_pdf_location", |workspace, relative_path, manuscript| {
                    AgentCall::LocateSourceInPdf { workspace, relative_path, manuscript, pdf_revision, file, line, column }
                })
                .await.map(Response::SourcePdfLocation).unwrap_or_else(|error| error),
            Request::SearchCitations { document, query, limit } => self
                .writing_query(&document, "citation_matches", |workspace, relative_path| {
                    AgentCall::SearchCitations { workspace, relative_path, query, limit }
                })
                .await.map(|matches| Response::CitationMatches { matches }).unwrap_or_else(|error| error),
            Request::CheckCitations { document } => self
                .writing_query(&document, "citation_diagnostics", |workspace, relative_path| {
                    AgentCall::CheckCitations { workspace, relative_path }
                })
                .await.map(Response::CitationDiagnostics).unwrap_or_else(|error| error),
            Request::ListCitationLiterature { document, key, bib_file, offset } => self
                .writing_query(&document, "citation_literature", |workspace, relative_path| {
                    AgentCall::ListCitationLiterature { workspace, relative_path, key, bib_file, offset }
                })
                .await.map(Response::CitationLiterature).unwrap_or_else(|error| error),
            Request::ListCitationLocations { document, key, bib_file, offset } => self
                .writing_query(&document, "citation_locations", |workspace, relative_path| {
                    AgentCall::ListCitationLocations { workspace, relative_path, key, bib_file, offset }
                })
                .await.map(Response::CitationLocations).unwrap_or_else(|error| error),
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
                if !valid_request_id(&operation_id) || operation_id.len() > 4096
                    || !valid_document_text(&text)
                {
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

    async fn create_file(&self, toryo_id: String, reference: Option<String>, dir: String, name: String) -> Response {
        use fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT;
        if !fuzukue_server_protocol::valid_creation_path(&dir, &name) {
            return error("invalid_name", "Use a relative directory and a single file name");
        }
        let Some(route) = self.settings.host(&toryo_id).filter(|route| route.writable) else {
            return error("forbidden", "The selected environment is unavailable or read-only");
        };
        let _paths = self.document_paths.write().await;
        let folder = match reference {
            None => None,
            Some(id) => {
                let Ok(folders) = self.store.reference_folders() else {
                    return error("storage", "Could not read saved folders");
                };
                let Some(folder) = folders.into_iter().find(|f| f.toryo_id == toryo_id && f.id() == id) else {
                    return error("forbidden", "The selected folder is not registered");
                };
                Some(folder.path)
            }
        };
        let root = if folder.as_deref().is_some_and(is_environment_path) {
            ENVIRONMENT_DOCUMENT_ROOT
        } else if !route.project_workspace.is_empty() && route.project_workspace != ENVIRONMENT_DOCUMENT_ROOT {
            &route.project_workspace
        } else {
            return error("forbidden", "Choose a registered folder on this environment");
        };
        let reply = route.command(json!({
            "op": "create_file", "workspace": root, "reference": folder, "dir": dir, "name": name,
        }), "file_created").await;
        let path = match reply {
            Ok(serde_json::Value::String(path)) => path,
            Err(cause) => return match cause.downcast_ref::<RemoteError>().map(RemoteError::kind) {
                Some("DocumentDestinationExists") => error("already_exists", "That name is already in use"),
                Some("OutsideWorkspace" | "Forbidden") => error("forbidden", "The folder is outside the workspace or not writable"),
                Some("InvalidInput") => error("invalid_name", "Invalid file or folder name"),
                Some("NotFound") => error("not_found", "The folder no longer exists"),
                _ => error("toryo_unavailable", "Toryo could not confirm creation. Check the folder before retrying."),
            },
            _ => return error("toryo_unavailable", "Invalid creation receipt"),
        };
        let locator = DocumentLocator { toryo_id, root_id: root.into(), relative_path: path };
        let document = match self.store.register_document(&locator, &name, None) {
            Ok(DocumentOutcome::Accepted(document)) => Some(document),
            _ => None, // The file exists even if opening an editor failed.
        };
        Response::FileCreated { document }
    }

    pub(super) fn document_route(&self, id: &str) -> Result<(DocumentLocator, Toryo), Response> {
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

    pub(super) async fn file_revision(&self, id: &str, watch: &mut RevisionWatch) -> Result<String, Response> {
        let (locator, route) = self.document_route(id)?;
        if watch.locator.as_ref() != Some(&locator) {
            watch.stream = match route.file_stream(&locator, true).await {
                Ok(stream) => Some(stream),
                Err(cause) if cause.is::<crate::bridge::MissingCapability>() => None,
                Err(_) => return Err(error("toryo_unavailable", "Could not open the revision stream")),
            };
            watch.locator = Some(locator.clone());
        }
        if let Some(stream) = &mut watch.stream {
            // Recheck the locator after waiting without holding the rename
            // guard. A rename must neither block nor deliver a stale digest.
            let next = stream.next_revision().await;
            if self.document_route(id)?.0 != locator {
                *watch = RevisionWatch::default();
                return Err(rename_pending());
            }
            return next.map_err(|_| {
                *watch = RevisionWatch::default();
                error("toryo_unavailable", "Toryo could not read the revision")
            });
        }
        match self.read_document(id).await {
            Ok(snapshot) => Ok(snapshot.revision),
            Err(response) if super::document_renames::is_rename_pending(&response) => Err(response),
            Err(_) => self.read_file_chunk(id, 0).await.map(|chunk| chunk.revision),
        }
    }

    async fn open_file_stream(&self, id: &str) -> Result<(crate::bridge::Session, fuzukue_server_protocol::FileChunk), Response> {
        // Resolve the path and acquire the snapshot under the rename guard.
        // Release it before any writes to a potentially slow client.
        let _paths = self.document_paths.read().await;
        let (locator, route) = self.document_route(id)?;
        let mut stream = route.file_stream(&locator, false).await.map_err(|cause| {
            if cause.is::<crate::bridge::MissingCapability>() {
                error("unsupported_capability", "Toryo requires individual file chunk requests")
            } else {
                error("toryo_unavailable", "Could not open the file stream")
            }
        })?;
        let first = stream.next_file_chunk().await.map_err(|cause| {
            match cause.downcast_ref::<RemoteError>().map(RemoteError::kind) {
                Some("DocumentTooLarge") => file_too_large(),
                _ => error("toryo_unavailable", "Toryo could not read the file"),
            }
        })?;
        Ok((stream, first))
    }

    pub(super) async fn send_file_stream(
        &self, id: String, output: &mut (impl tokio::io::AsyncWrite + Unpin),
    ) -> anyhow::Result<()> {
        let (stream, chunk) = match self.open_file_stream(&id).await {
            Ok(pair) => pair,
            Err(response) => return super::send(output, response).await,
        };
        Self::send_snapshot(id, stream, chunk, output).await
    }

    pub(super) async fn send_snapshot(
        id: String, mut stream: crate::bridge::Session, mut chunk: fuzukue_server_protocol::FileChunk,
        output: &mut (impl tokio::io::AsyncWrite + Unpin),
    ) -> anyhow::Result<()> {
        use fuzukue_server_protocol::{FILE_CHUNK_BYTES, MAX_FILE_BYTES};
        let size = chunk.size;
        let revision = chunk.revision.clone();
        let pdf_revision = chunk.pdf_revision.clone();
        let mut offset = 0;
        loop {
            let length = (size - offset).min(FILE_CHUNK_BYTES as u64);
            anyhow::ensure!(size <= MAX_FILE_BYTES && chunk.size == size && chunk.offset == offset
                && chunk.revision == revision && chunk.pdf_revision == pdf_revision
                && chunk.data.len() as u64 == length.div_ceil(3) * 4,
                "Invalid file stream frame");
            super::send(output, Response::FileChunk { document_id: id.clone(), chunk }).await?;
            offset += length;
            if offset == size { return Ok(()); }
            chunk = stream.next_file_chunk().await?;
        }
    }

    async fn read_document_range(
        &self, id: &str, offset: usize, length: usize, revision: Option<&str>,
    ) -> Result<fuzukue_server_protocol::DocumentChunk, Response> {
        let _paths = self.document_paths.read().await;
        let (locator, route) = self.document_route(id)?;
        let value = route.agent(json!({
            "op": "read_document_range", "workspace": locator.root_id,
            "relative_path": locator.relative_path, "offset": offset, "length": length, "revision": revision,
        }), "document_range").await.map_err(|cause| {
            match cause.downcast_ref::<RemoteError>().map(RemoteError::kind) {
                Some("DocumentTooLarge") => file_too_large(),
                Some("DocumentRevisionChanged") => error("revision_changed", "The document changed during the read"),
                Some("InvalidInput") => error("invalid_request", "Invalid UTF-8 document range"),
                Some("NotFound") => error("not_found", "The document or its Toryo root is missing"),
                Some("Forbidden" | "OutsideWorkspace") => error("forbidden", "Toryo denied access to the document"),
                _ => error("toryo_unavailable", "Toryo could not read the document range"),
            }
        })?;
        serde_json::from_value::<fuzukue_server_protocol::DocumentChunk>(value).ok()
            .filter(|chunk| chunk.matches_request(offset, length, revision))
            .ok_or_else(|| error("toryo_unavailable", "Toryo returned an invalid document range"))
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

    async fn writing_query<T: serde::de::DeserializeOwned>(
        &self,
        id: &str,
        reply: &str,
        call: impl FnOnce(WorkspaceId, String) -> AgentCall,
    ) -> Result<T, Response> {
        self.writing_query_with_source(id, None, reply, |workspace, path, _| call(workspace, path)).await
    }

    async fn writing_query_with_source<T: serde::de::DeserializeOwned>(
        &self,
        id: &str,
        manuscript: Option<String>,
        reply: &str,
        call: impl FnOnce(WorkspaceId, String, Option<String>) -> AgentCall,
    ) -> Result<T, Response> {
        let _paths = self.document_paths.read().await;
        let (locator, route) = self.document_route(id)?;
        // Both IDs are resolved under the same rename guard. Never let the
        // client supply a source directory or switch workspaces for a PDF.
        let source = if let Some(id) = manuscript {
            let (source, _) = self.document_route(&id)?;
            if !locator.is_manuscript_output(&source) {
                return Err(error("forbidden", "The PDF is outside the manuscript folder"));
            }
            Some(source.relative_path)
        } else {
            None
        };
        let call = call(WorkspaceId(locator.root_id), locator.relative_path, source);
        let value = route.agent(json!(call), reply).await.map_err(|cause| {
            if cause.is::<crate::bridge::MissingCapability>() {
                return error("unsupported_capability", "This Toryo has not implemented the requested writing capability");
            }
            match cause.downcast_ref::<RemoteError>().map(RemoteError::kind) {
                Some("DocumentTooLarge") => file_too_large(),
                Some("DocumentRevisionChanged") => error("revision_changed", "The document changed during the read"),
                Some("NotImplemented") => error("not_implemented", "Writing query not implemented on this Toryo"),
                Some("NotFound") => error("not_found", "The requested document or location is missing"),
                Some("Forbidden" | "OutsideWorkspace") => error("forbidden", "Toryo denied access to the document"),
                Some("InvalidInput") => error("invalid_request", "Invalid writing query"),
                _ => error("toryo_unavailable", "Toryo could not query the document"),
            }
        })?;
        serde_json::from_value(value).map_err(|_| error("toryo_unavailable", "Toryo returned an invalid writing reply"))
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
                json!(toryo_core::local::Request::WriteDocument {
                    workspace: WorkspaceId(locator.root_id),
                    relative_path: locator.relative_path,
                    expected_revision,
                    text,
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
                    _ if cause.is::<crate::bridge::MissingCapability>() => error(
                        "unsupported_capability", "Update Toryo before saving large documents",
                    ),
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
    if route.embedded.is_some() || !is_environment_path(path) {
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
    if store.register_listing(&toryo_id, root_id, &mut entries).is_err() {
        return error("storage", "Could not register a document");
    }
    Response::FileEntries { toryo_id, relative_path, entries }
}

pub(super) fn file_too_large() -> Response {
    error("file_too_large", "The file exceeds the read limit")
}

fn save_unconfirmed() -> Response {
    error(
        "toryo_unavailable",
        "Toryo could not confirm the save. Reload the document and check for a .fuzukue-recovery- directory beside it before retrying.",
    )
}
