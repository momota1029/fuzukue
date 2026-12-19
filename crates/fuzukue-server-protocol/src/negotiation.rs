//! The version window and capability handshake shared by both local protocols.

use serde::{Deserialize, Serialize};
use std::{sync::OnceLock, time::SystemTime};

pub const LEGACY: u32 = 1;
pub const CURRENT: u32 = 3;
pub const CLIENT_PUSH_UPDATE: &str = "client_push_update";
pub const MANAGED_UPDATE: &str = "managed_update";
pub const DURABLE_REPLAY: &str = "durable_replay";
pub const INTEGRATION_PREFLIGHT: &str = "integration_preflight";
pub const INTEGRATION_RETRY: &str = "integration_retry";
/// Ordered promotion, conflict paths and dependency-aware work snapshots.
pub const JOB_ORCHESTRATION: &str = "job_orchestration";
pub const INTEGRATION_QUEUE: &str = "integration_queue";
pub const CONFLICT_RESOLUTION: &str = "conflict_resolution";
pub const SYNCTEX_NAVIGATION: &str = "synctex_navigation";
pub const CITATIONS: &str = "citations";
pub const CITATION_LOCATIONS: &str = "citation_locations";
pub const CITATION_LITERATURE: &str = "citation_literature";
/// Include the exact bytes that failed the write precondition in a conflict receipt.
pub const DOCUMENT_CONFLICT_SNAPSHOT: &str = "document_conflict_snapshot";
/// A 256 KiB editable snapshot with bounded base64 fields above 64 KiB.
pub const LARGE_DOCUMENTS: &str = "large_documents_v1";
pub const YUMARK_IMAGES: &str = "yumark_images_v1";
pub const DOCUMENT_EVENTS: &str = "document_events";
pub const UPDATE_STATUS: &str = "update_status";
pub const CONVERSATION_MODEL_CHOICES: &str = "conversation_model_choices";
pub const TORYO_WORKSPACE_SLOTS: &str = "toryo_workspace_slots";
pub const CHAT_DEFAULTS: &str = "chat_defaults";
pub const ROLE_MODEL_SETTINGS: &str = "role_model_settings";
pub const ROLE_MODEL_FAST: &str = "role_model_fast";
pub const ROLE_MODEL_STREAM: &str = "role_model_stream";
pub const CONVERSATION_MODEL_SETTINGS: &str = "conversation_model_settings";
pub const REGENERATE_REPLY: &str = "regenerate_reply";
pub const CHAT_TITLE_UPDATES: &str = "chat_title_updates";
pub const CONVERSATION_ALERTS: &str = "conversation_alerts";
pub const THREAD_HISTORY_PAGES: &str = "thread_history_pages";
/// Optional live fields on OpenWork.desk, independent of replayed history.
pub const DESK_ACTIVITY: &str = "desk_activity";
pub const CHAT_FOLLOWUPS: &str = "chat_followups";
pub const RESEARCH_OVERVIEW: &str = "research_overview_v1";
pub const BREAK_CHAT: &str = "break_chat_v1";
pub const PLAN_DISPATCH: &str = "plan_dispatch_v1";
pub const RESEARCH_DESK: &str = "research_desk_v1";
pub const DESK_REPLY_PREVIEW: &str = "desk_reply_preview";
/// SubscribeEditorTabWithDocumentEvents also carries OpenWork snapshots.
/// Snapshots have no event cursor and are never replayed as history.
pub const TAB_WORK_EVENTS: &str = "tab_work_events";
pub const DESK_UI: &str = "desk_ui_v1";
/// Adds workspace-bound app calls and the built-in app tab kind to a desk UI post.
pub const DESK_YUMARK_APP: &str = "desk_yumark_app_v2";
pub const DESK_PAPERS: &str = "desk_papers";
/// The host can select a per-directory policy for a particular worker mode.
pub const DIRECTORY_MODE: &str = "directory_mode";
pub const PDF_BATCH: &str = "pdf_batch_v1";
pub const FILE_STREAM: &str = "file_stream";
/// Additive on the Dev relay, independent of the Workbench protocol number.
pub const CREATE_FILE_PROTOCOL: &str = "create_file_v1";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol_current: u32,
    pub protocol_min: u32,
    pub protocol_max: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HelloAck {
    #[serde(flatten)]
    pub offer: Hello,
    pub version: u32,
    pub enabled_capabilities: Vec<String>,
}

pub const INCOMPATIBLE_VERSION: &str = "incompatible_version";
pub const UPDATE_REQUIRED: &str =
    "Protocol versions are incompatible. Update or roll back through a compatible intermediate release.";

/// The writing features negotiated on one connection. Legacy connections get none.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WritingCapabilities {
    pub synctex_navigation: bool,
    pub citations: bool,
    pub citation_locations: bool,
    pub citation_literature: bool,
    pub conflict_snapshot: bool,
    pub large_documents: bool,
    pub yumark_images: bool,
}

impl WritingCapabilities {
    pub const IMPLEMENTED: Self = Self {
        synctex_navigation: crate::synctex_navigation::IMPLEMENTED,
        citations: crate::citations::IMPLEMENTED,
        citation_locations: true,
        citation_literature: true,
        conflict_snapshot: true,
        large_documents: true,
        yumark_images: true,
    };

    pub fn document_limit(self) -> usize {
        if self.large_documents { crate::MAX_DOCUMENT_BYTES } else { crate::LEGACY_DOCUMENT_BYTES }
    }

    pub fn supports(self, capability: &str) -> bool {
        match capability {
            SYNCTEX_NAVIGATION => self.synctex_navigation,
            CITATIONS => self.citations,
            CITATION_LOCATIONS => self.citation_locations,
            CITATION_LITERATURE => self.citation_literature,
            DOCUMENT_CONFLICT_SNAPSHOT => self.conflict_snapshot,
            LARGE_DOCUMENTS => self.large_documents,
            YUMARK_IMAGES => self.yumark_images,
            _ => false,
        }
    }
}

impl crate::Request {
    pub fn writing_capability(&self) -> Option<&'static str> {
        match self {
            Self::ReadYumarkImage { .. } | Self::ImportYumarkImage { .. } | Self::YumarkImageData { .. } => Some(YUMARK_IMAGES),
            Self::WriteDocument { text, .. } if text.len() > crate::LEGACY_DOCUMENT_BYTES => Some(LARGE_DOCUMENTS),
            Self::PostDocumentEdit { edit, .. } if edit.base.text.len() > crate::LEGACY_DOCUMENT_BYTES => Some(LARGE_DOCUMENTS),
            Self::PreviewDocumentEdit { base, proposal, .. }
                if base.text.len().max(proposal.text.len()) > crate::LEGACY_DOCUMENT_BYTES => Some(LARGE_DOCUMENTS),
            Self::LocatePdf { .. } | Self::LocateSourceInPdf { .. } => Some(SYNCTEX_NAVIGATION),
            Self::SearchCitations { .. } | Self::CheckCitations { .. } => Some(CITATIONS),
            Self::ListCitationLocations { .. } => Some(CITATION_LOCATIONS),
            Self::ListCitationLiterature { .. } => Some(CITATION_LITERATURE),
            _ => None,
        }
    }
}

impl Hello {
    pub fn local(capabilities: &[&str]) -> Self {
        static INSTANCE: OnceLock<String> = OnceLock::new();
        let instance_id = INSTANCE.get_or_init(|| {
            let nanos = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            format!("{}-{nanos}", std::process::id())
        });
        Self {
            protocol_current: CURRENT,
            protocol_min: LEGACY,
            protocol_max: CURRENT,
            capabilities: capabilities.iter().map(|cap| (*cap).into()).collect(),
            instance_id: Some(instance_id.clone()),
        }
    }

    /// Offer each implemented writing feature on a document connection.
    pub fn with_writing(mut self) -> Self {
        for capability in [SYNCTEX_NAVIGATION, CITATIONS, CITATION_LOCATIONS, CITATION_LITERATURE, DOCUMENT_CONFLICT_SNAPSHOT, LARGE_DOCUMENTS, YUMARK_IMAGES] {
            if WritingCapabilities::IMPLEMENTED.supports(capability)
                && !self
                    .capabilities
                    .iter()
                    .any(|offered| offered == capability)
            {
                self.capabilities.push(capability.into());
            }
        }
        self
    }

    pub fn negotiate(&self, peer: &Self) -> Option<HelloAck> {
        let version = self.protocol_max.min(peer.protocol_max);
        if !(self.protocol_min..=self.protocol_max).contains(&self.protocol_current)
            || !(peer.protocol_min..=peer.protocol_max).contains(&peer.protocol_current)
            || (version > LEGACY && self.protocol_current.abs_diff(peer.protocol_current) > 1)
            || version < self.protocol_min.max(peer.protocol_min)
        {
            return None;
        }
        Some(HelloAck {
            offer: self.clone(),
            version,
            enabled_capabilities: self
                .capabilities
                .iter()
                .filter(|cap| {
                    version > LEGACY
                        && (version >= 3 || !matches!(cap.as_str(), SYNCTEX_NAVIGATION | CITATIONS | CITATION_LOCATIONS | CITATION_LITERATURE | DOCUMENT_CONFLICT_SNAPSHOT | LARGE_DOCUMENTS | YUMARK_IMAGES))
                        && peer.capabilities.contains(cap)
                })
                .cloned()
                .collect(),
        })
    }

    pub fn accepts(&self, ack: &HelloAck) -> bool {
        ack.offer.negotiate(self).as_ref() == Some(ack)
    }
}

impl HelloAck {
    pub fn writing(&self) -> WritingCapabilities {
        WritingCapabilities {
            synctex_navigation: self.supports(SYNCTEX_NAVIGATION),
            citations: self.supports(CITATIONS),
            citation_locations: self.supports(CITATION_LOCATIONS),
            citation_literature: self.supports(CITATION_LITERATURE),
            conflict_snapshot: self.supports(DOCUMENT_CONFLICT_SNAPSHOT),
            large_documents: self.supports(LARGE_DOCUMENTS),
            yumark_images: self.supports(YUMARK_IMAGES),
        }
    }

    pub fn supports(&self, capability: &str) -> bool {
        self.enabled_capabilities
            .iter()
            .any(|cap| cap == capability)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_file_requires_an_explicit_offer_from_both_peers() {
        let current = Hello::local(&[CREATE_FILE_PROTOCOL]);
        let previous = Hello::local(&[DOCUMENT_EVENTS]);
        assert!(!previous.negotiate(&current).unwrap().supports(CREATE_FILE_PROTOCOL));
        assert!(!current.negotiate(&previous).unwrap().supports(CREATE_FILE_PROTOCOL));
        assert!(current.negotiate(&current).unwrap().supports(CREATE_FILE_PROTOCOL));
    }

    #[test]
    fn negotiates_highest_common_version_and_capabilities() {
        let local = Hello::local(&[DURABLE_REPLAY, DOCUMENT_EVENTS]);
        let peer = Hello::local(&[DURABLE_REPLAY, "future_capability"]);
        let ack = local.negotiate(&peer).unwrap();
        assert_eq!(ack.version, CURRENT);
        assert_eq!(ack.enabled_capabilities, [DURABLE_REPLAY]);
        assert!(peer.accepts(&ack));

        let previous = Hello {
            protocol_current: LEGACY,
            protocol_min: LEGACY,
            protocol_max: LEGACY,
            ..peer.clone()
        };
        let ack = local.negotiate(&previous).unwrap();
        assert_eq!(ack.version, LEGACY);
        assert!(ack.enabled_capabilities.is_empty());

        let too_new = Hello {
            protocol_current: CURRENT + 2,
            protocol_min: LEGACY,
            protocol_max: CURRENT + 2,
            ..peer
        };
        assert!(local.negotiate(&too_new).is_none());
    }
}
