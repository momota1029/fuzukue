use super::{error, missing_document, Server};
use crate::bridge::RemoteError;
use fuzukue_server_protocol::{
    preview_document_edit, valid_document_text, DocumentSnapshot, Request, Response,
};
use serde_json::json;

impl Server {
    pub(super) async fn document_read_request(&self, request: Request) -> Response {
        match request {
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
            _ => unreachable!("document reads only"),
        }
    }

    async fn read_document(&self, id: &str) -> Result<DocumentSnapshot, Response> {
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
}
