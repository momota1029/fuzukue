//! Host-side SyncTeX handlers. Resolve the PDF under the actor's document
//! route and verify both build digests before using or returning a hit.
use crate::{ActorId, Error, ToryoCore, WorkspaceId};
use fuzukue_server_protocol::{PdfRevision, PdfSourceLocation, SourcePdfLocation};

impl ToryoCore {
    pub(crate) fn locate_pdf(
        &self,
        _actor: &ActorId,
        _workspace: &WorkspaceId,
        _relative_path: &str,
        _pdf_revision: PdfRevision,
        _point: (usize, f32, f32),
    ) -> Result<PdfSourceLocation, Error> {
        Err(Error::NotImplemented)
    }

    pub(crate) fn locate_source_in_pdf(
        &self,
        _actor: &ActorId,
        _workspace: &WorkspaceId,
        _relative_path: &str,
        _pdf_revision: PdfRevision,
        _source: (&str, u64, Option<u64>),
    ) -> Result<SourcePdfLocation, Error> {
        Err(Error::NotImplemented)
    }
}
