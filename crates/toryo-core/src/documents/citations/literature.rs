//! Explicit, read-only query. Never scan the store while typing in the picker.
use super::{document_path, ActorId, Error, Manuscript, Path, ToryoCore, WorkspaceId};
use fuzukue_server_protocol::citations::{CitationLiterature, LiteratureIssue, LiteratureItem};
use sha2::{Digest, Sha256};

mod groups;
mod pool;

impl ToryoCore {
    pub fn citation_literature(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        relative_path: &str,
        key: &str,
        bib_file: &str,
        offset: usize,
    ) -> Result<CitationLiterature, Error> {
        // Only a registered workspace identifies the project's authorized root.
        let project = self.document_root(actor, workspace)?;
        let manuscript = Manuscript::load_project(&project, relative_path)?;
        manuscript.literature(&project, key, bib_file, offset)
    }
}

impl Manuscript {
    fn literature(
        &self,
        project: &Path,
        key: &str,
        bib_file: &str,
        offset: usize,
    ) -> Result<CitationLiterature, Error> {
        let usage = self.usage(key, bib_file);
        if !usage.declared || usage.ambiguous || usage.count == 0 {
            return Err(Error::NotFound);
        }
        // bib_file is an exact filter on the saved index, never an input path.
        let bib = &self.declared[bib_file];
        let entry = &bib
            .entries
            .iter()
            .find(|(k, _)| k == key)
            .ok_or(Error::NotFound)?
            .1;

        let mut items = Vec::new();
        let mut issues = Vec::new();
        // An unsupported store must not suppress valid legacy claims, or vice versa.
        for result in [
            pool::read(project, key, entry),
            groups::read(project, self, key),
        ] {
            match result {
                Ok(mut rows) => items.append(&mut rows),
                Err(issue) => issues.push(issue),
            }
        }
        if offset > items.len() {
            return Err(Error::InvalidInput);
        }
        let mut digest = Sha256::new();
        digest.update(&bib.text.as_bytes()[entry.span.clone()]);
        let mut end = offset;
        let mut bytes = 0;
        for (i, item) in items.iter().enumerate() {
            let encoded = serde_json::to_vec(item).map_err(|_| Error::InvalidInput)?;
            digest.update(&encoded);
            if i == end && end - offset < 24 && bytes + encoded.len() <= PAGE_BYTES {
                bytes += encoded.len();
                end += 1;
            }
        }
        digest.update(serde_json::to_vec(&issues).map_err(|_| Error::InvalidInput)?);
        let next_offset = (end < items.len()).then_some(end);
        Ok(CitationLiterature {
            revision: format!("{:x}", digest.finalize()),
            items: items.drain(offset..end).collect(),
            issues,
            next_offset,
        })
    }
}

// Leave room for the envelope and per-input diagnostics in a 32 KiB reply.
const PAGE_BYTES: usize = 28 * 1024;
type Rows = Result<Vec<LiteratureItem>, LiteratureIssue>;

#[derive(Default)]
struct Projection {
    items: Vec<LiteratureItem>,
    bytes: usize,
}

impl Projection {
    fn push(&mut self, item: LiteratureItem) -> Result<(), LiteratureIssue> {
        let size = serde_json::to_vec(&item)
            .map_err(|_| LiteratureIssue::LimitExceeded)?
            .len();
        self.bytes += size;
        if size > PAGE_BYTES || self.bytes > 8 * 1024 * 1024 || self.items.len() >= 20_000 {
            return Err(LiteratureIssue::LimitExceeded);
        }
        self.items.push(item);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
