use super::{error, missing_document, valid_relative_path, valid_request_id, Server};
use crate::{
    bridge::RemoteError,
    settings::Toryo,
    store::document_renames::{DocumentRename, RenameAdmission, RENAMED, UNCONFIRMED},
};
use fuzukue_server_protocol::{is_environment_path, DocumentLocator, Response, ENVIRONMENT_DOCUMENT_ROOT};
use serde_json::json;

#[cfg(all(test, target_os = "linux"))]
mod tests;

impl Server {
    pub(super) async fn rename_document(
        &self,
        id: &str,
        operation_id: &str,
        destination: &str,
        expected_revision: &str,
    ) -> Response {
        if !valid_request_id(operation_id)
            || !(valid_relative_path(destination) || is_environment_path(destination))
            || expected_revision.is_empty()
        {
            return error(
                "invalid_request",
                "A rename ID, destination path and document revision are required",
            );
        }

        // A folder listing must register its entries before a rename can move them.
        // The durable reservation also covers other registration paths and restarts.
        let _paths = self.document_paths.write().await;
        let rename = match self.store.begin_document_rename(
            id,
            operation_id,
            destination,
            expected_revision,
            |locator| {
                let valid = if locator.root_id == ENVIRONMENT_DOCUMENT_ROOT {
                    is_environment_path(destination)
                } else {
                    valid_relative_path(destination)
                };
                valid && self.rename_route(locator).is_some()
            },
        ) {
            Ok(RenameAdmission::Recorded(rename)) => rename,
            Ok(RenameAdmission::Missing) => return missing_document(),
            Ok(RenameAdmission::Conflict) => {
                return error(
                    "conflict",
                    "The rename ID was already used with different arguments",
                )
            }
            Ok(RenameAdmission::Pending) => return rename_pending(),
            Ok(RenameAdmission::DestinationExists) => {
                return rename_error("DocumentDestinationExists")
            }
            Ok(RenameAdmission::SamePath) => {
                return error(
                    "invalid_request",
                    "The destination must differ from the current path",
                )
            }
            Ok(RenameAdmission::ToryoUnavailable) => return toryo_unavailable(),
            Err(_) => return error("storage", "Could not record the document rename"),
        };
        if let Some(outcome) = rename
            .outcome
            .as_deref()
            .filter(|outcome| *outcome != UNCONFIRMED)
        {
            return rename_response(id, operation_id, &rename, outcome);
        }

        let retry_response = || match rename.outcome.as_deref() {
            Some(UNCONFIRMED) => rename_error(UNCONFIRMED),
            _ => rename_pending(),
        };
        let Some(route) = self.rename_route(&rename.source) else {
            return retry_response();
        };
        let result = route
            .command(
                json!({
                    "op": "rename_document",
                    "request": rename.request_id,
                    "workspace": rename.source.root_id,
                    "source": rename.source.relative_path,
                    "destination": rename.destination,
                    "expected_revision": rename.expected_revision,
                }),
                "document_renamed",
            )
            .await;
        let outcome = match &result {
            Ok(_) => RENAMED,
            Err(cause) => match cause.downcast_ref::<RemoteError>().map(RemoteError::kind) {
                Some(
                    kind @ ("DocumentDestinationExists"
                    | "DocumentRevisionChanged"
                    | "DocumentRenameUnavailable"
                    | "InvalidInput"
                    | "OutsideWorkspace"
                    | "NotFound"),
                ) => kind,
                Some(UNCONFIRMED | "RequestExpired" | "RequestConflict") => UNCONFIRMED,
                // Authentication and transport errors can also occur during replay.
                _ => return retry_response(),
            },
        };
        match self
            .store
            .finish_document_rename(id, operation_id, &rename, outcome)
        {
            Ok(recorded) => rename_response(id, operation_id, &rename, &recorded),
            Err(_) if outcome == UNCONFIRMED => rename_error(UNCONFIRMED),
            Err(_) => rename_pending(),
        }
    }

    fn rename_route(&self, locator: &DocumentLocator) -> Option<Toryo> {
        self.settings
            .host(&locator.toryo_id)
            .filter(|route| locator.root_id == ENVIRONMENT_DOCUMENT_ROOT || route.project_workspace == locator.root_id)
    }
}

pub(super) fn rename_pending() -> Response {
    error(
        "document_rename_pending",
        "A document rename is pending. Retry with its original operation ID and arguments.",
    )
}

pub(super) fn is_rename_pending(response: &Response) -> bool {
    matches!(response, Response::Error { code, .. }
        if matches!(code.as_str(), "document_rename_pending" | "document_rename_unconfirmed"))
}

fn toryo_unavailable() -> Response {
    error(
        "toryo_unavailable",
        "The document's Toryo workspace is unavailable",
    )
}

pub(super) fn rename_error(kind: &str) -> Response {
    match kind {
        UNCONFIRMED => error(
            "document_rename_unconfirmed",
            "Toryo could not confirm the file's location. Retry with the original operation ID and arguments before reconciling the workspace.",
        ),
        "DocumentDestinationExists" => error("document_destination_exists", "The destination already exists"),
        "DocumentRevisionChanged" => error("document_revision_changed", "Reload the document before renaming it"),
        "DocumentRenameUnavailable" => error("document_rename_unavailable", "Toryo cannot move the document to this destination"),
        "InvalidInput" => error("document_rename_unavailable", "The source or destination cannot be used for this rename"),
        "OutsideWorkspace" => error("forbidden", "Toryo denied access to the source or destination"),
        "NotFound" => error("not_found", "The source document or destination folder is missing"),
        _ => rename_pending(),
    }
}

fn rename_response(
    id: &str,
    operation_id: &str,
    rename: &DocumentRename,
    outcome: &str,
) -> Response {
    if outcome == RENAMED {
        Response::DocumentRenamed {
            document_id: id.into(),
            operation_id: operation_id.into(),
            locator: rename.destination_locator(),
            display_name: rename.display_name().into(),
        }
    } else {
        rename_error(outcome)
    }
}
