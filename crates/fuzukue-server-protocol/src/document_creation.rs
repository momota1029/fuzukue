use crate::{Document, DocumentId};
use serde::{de, Deserialize, Deserializer, Serialize};
use std::collections::HashSet;

/// The intended output of one document-generation job, relative to its workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentGeneration {
    pub paths: Vec<String>,
    #[serde(default)]
    pub main_path: Option<String>,
    #[serde(default)]
    pub main_explicit: bool,
}

impl DocumentGeneration {
    pub fn is_valid(&self) -> bool {
        if self.paths.is_empty() || self.paths.len() > 32 {
            return false;
        }
        let mut unique = HashSet::new();
        self.paths.iter().all(|path| {
            path.len() <= 1024
                && !path.contains(['\\', ':'])
                && !path.chars().any(char::is_control)
                && path.split('/').all(|part| {
                    !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case(".git")
                })
                && unique.insert(path)
        }) && self
            .main_path
            .as_ref()
            .is_none_or(|path| unique.contains(path))
            && (!self.main_explicit || self.main_path.is_some() || self.paths.len() == 1)
    }
}

/// A durable Toryo receipt. It contains only files successfully published to the workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedDocuments {
    pub root_id: String,
    pub paths: Vec<String>,
}

/// One completed generation, replayed with the same identity on every connection.
#[derive(Debug, Clone, Serialize)]
pub struct DocumentCreation {
    pub event_id: String,
    pub conversation_id: String,
    pub operation_id: String,
    pub documents: Vec<Document>,
    pub main_document_id: Option<DocumentId>,
    pub main_explicit: bool,
}

impl<'de> Deserialize<'de> for DocumentCreation {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            event_id: String,
            conversation_id: String,
            operation_id: String,
            documents: Vec<Document>,
            main_document_id: Option<DocumentId>,
            main_explicit: bool,
        }

        let wire = Wire::deserialize(deserializer)?;
        let ids = wire
            .documents
            .iter()
            .map(|document| &document.id)
            .collect::<HashSet<_>>();
        if ids.is_empty()
            || ids.len() != wire.documents.len()
            || wire
                .main_document_id
                .as_ref()
                .is_some_and(|id| !ids.contains(id))
            || (wire.main_explicit && wire.main_document_id.is_none())
        {
            return Err(de::Error::custom(
                "invalid document creation candidates or main document",
            ));
        }
        Ok(Self {
            event_id: wire.event_id,
            conversation_id: wire.conversation_id,
            operation_id: wire.operation_id,
            documents: wire.documents,
            main_document_id: wire.main_document_id,
            main_explicit: wire.main_explicit,
        })
    }
}
