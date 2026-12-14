//! Host-side citation handlers. The manuscript root is a routed document.
use crate::{ActorId, Error, ToryoCore, WorkspaceId};
use fuzukue_server_protocol::{CitationDiagnostics, CitationMatch};

impl ToryoCore {
    pub(crate) fn search_citations(
        &self,
        _actor: &ActorId,
        _workspace: &WorkspaceId,
        _relative_path: &str,
        _query: &str,
        _limit: u32,
    ) -> Result<Vec<CitationMatch>, Error> {
        Err(Error::NotImplemented)
    }

    pub(crate) fn check_citations(
        &self,
        _actor: &ActorId,
        _workspace: &WorkspaceId,
        _relative_path: &str,
    ) -> Result<CitationDiagnostics, Error> {
        Err(Error::NotImplemented)
    }
}
