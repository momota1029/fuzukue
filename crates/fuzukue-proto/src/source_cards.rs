use serde::{Deserialize, Serialize};

use crate::{MathMacro, SourceRange};

use std::{io::{self, Read, Write}, sync::Arc};

const COMPRESSED_SOURCE_CARDS: &[u8] = b"FZSC\x01";

/// Compress a bounded source-card envelope when the resulting frame is smaller.
pub fn compress_source_cards(json: &[u8]) -> Option<Vec<u8>> {
    if !(2048..=crate::DECK_PAGE_BYTES).contains(&json.len()) {
        return None;
    }
    let mut encoder = flate2::write::GzEncoder::new(
        COMPRESSED_SOURCE_CARDS.to_vec(), flate2::Compression::fast(),
    );
    encoder.write_all(json).ok()?;
    let frame = encoder.finish().ok()?;
    (frame.len() < json.len()).then_some(frame)
}

/// Decode one compressed source-card envelope, subject to the regular page limit.
pub fn decompress_source_cards(frame: &[u8]) -> io::Result<Option<String>> {
    let Some(gzip) = frame.strip_prefix(COMPRESSED_SOURCE_CARDS) else { return Ok(None) };
    let mut json = String::new();
    flate2::read::GzDecoder::new(gzip).take(crate::DECK_PAGE_BYTES as u64 + 1).read_to_string(&mut json)?;
    if json.len() > crate::DECK_PAGE_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Source cards exceed the WebSocket size limit"));
    }
    Ok(Some(json))
}

/// A versioned, byte- and count-bounded page of a manuscript's source cards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardsPage {
    pub offset: usize,
    pub next: Option<usize>,
    pub rows: SourceCardsRows,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "list", content = "items", rename_all = "snake_case")]
pub enum SourceCardsRows {
    Index(Vec<Arc<SourceCardIndex>>),
    Preview { index: Vec<Arc<SourceCardIndex>>, bodies: Vec<Arc<SourceCardBody>> },
    Bodies(Vec<Arc<SourceCardBody>>),
    Missing(Vec<SourceCardMissing>),
    Blocked(Vec<SourceCardBlock>),
    Diagnostics(Vec<SourceCardDiagnostic>),
    Changes(Vec<SourceCardsChange>),
    BodyChunk(SourceCardBodyChunk),
}

/// A subscriber's complete cached generation and requested first viewport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardsPreviewRequest {
    pub generation: Option<u64>,
    #[serde(default)]
    pub include_bodies: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bookmark: Option<SourceCardsBookmark>,
}

/// The saved card key and its former index, used if that key has disappeared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardsBookmark {
    pub key: String,
    pub item: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceCardsList {
    Index,
    Bodies,
    Missing,
    Blocked,
    Diagnostics,
    Changes,
    BodyChunk { unit: usize, text_offset: usize, span_offset: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardsSummary {
    pub generation: u64,
    pub units: usize,
    pub pending_count: usize,
    #[serde(default)]
    pub initial_additions: bool,
    pub missing: usize,
    pub blocked: usize,
    pub diagnostics: usize,
    pub delta_from: Option<u64>,
    pub delta_count: usize,
    pub details_changed: SourceCardsDetailsChanged,
    /// Sent on open and update. Omitted from replies to page requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub math_macros: Option<Arc<[MathMacro]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<Arc<SourceCardResources>>,
}

/// Root metadata and bibliography used when rendering a manuscript's cards.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardResources {
    pub title: String,
    pub author: String,
    pub bibliography: Vec<SourceCardReference>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale_numbers: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardReference {
    pub key: String,
    pub label: String,
    pub text: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardsDetailsChanged {
    pub missing: bool,
    pub blocked: bool,
    pub diagnostics: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SourceCardsChange {
    Remove { key: String },
    Put { unit: Arc<SourceCardIndex> },
    /// Insert or move a key after an existing key, or to the beginning.
    Place { key: String, after: Option<String> },
    Body { body: Arc<SourceCardBody> },
    /// The body changed. Obtain it separately if needed.
    BodyChanged { key: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardIndex {
    pub key: String,
    pub id: Option<String>,
    pub kind: SourceCardKind,
    pub section_path: Vec<SourceCardSection>,
    pub statuses: Vec<SourceCardStatus>,
    pub entry_key: Option<String>,
    pub content_hash: String,
    pub bytes: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_span: Option<SourceCardSpan>,
    /// Remaining source ranges of a unit that spans multiple source fragments.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_spans: Vec<SourceCardSpan>,
    /// Display numbers ordered by UTF-8 byte offset in the original card body.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub numbers: Vec<(usize, String)>,
}

/// A slice of a single oversized body with independent text and span cursors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardBodyChunk {
    pub key: String,
    pub text_offset: usize,
    pub text: String,
    pub next_text: Option<usize>,
    pub span_offset: usize,
    pub spans: Vec<SourceCardSpan>,
    pub next_span: Option<usize>,
}

/// Exact TeX and UTF-8 spans for a unit at the response generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardBody {
    pub key: String,
    pub text: String,
    pub spans: Vec<SourceCardSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardSection {
    pub id: Option<String>,
    pub command: String,
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardSpan {
    /// Slash-separated path relative to the manuscript root's directory.
    /// Parent components can lead to files elsewhere in the same Git worktree.
    pub path: String,
    pub range: SourceRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceCardKind {
    Paragraph,
    Theorem,
    Proof,
    Figure,
    Heading,
    Frame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceCardStatus {
    Confirmed,
    Added,
    Changed,
    Moved,
    SplitChild,
    SplitParent,
    MergeSurvivor,
    MergeRetired,
    Deleted,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardMissing {
    pub id: String,
    pub kind: SourceCardKind,
    pub text: String,
    pub status: SourceCardStatus,
    pub entry_key: String,
    pub successor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardBlock {
    pub entry_key: Option<String>,
    pub reason: SourceCardBlockReason,
    pub retained: Vec<String>,
    pub observed: Vec<SourceCardObservation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceCardBlockReason {
    Unresolved,
    PendingDamage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardObservation {
    pub kind: SourceCardKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardDiagnostic {
    pub span: SourceCardSpan,
    pub kind: SourceCardDiagnosticKind,
    pub severity: SourceCardSeverity,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceCardDiagnosticKind {
    Io,
    InvalidUtf8,
    InvalidInput,
    InputCycle,
    Incomplete,
    Unsupported,
    SkippedLatexdiff,
    Limit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceCardSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardsIssue {
    pub kind: SourceCardsIssueKind,
    pub message: String,
    pub diagnostics: Vec<SourceCardDiagnostic>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceCardsIssueKind {
    Resolve,
    NoRoot,
    SelectRoot,
    Repository,
    Locked,
    InvalidState,
    BaseMismatch,
    Scan,
    Storage,
    NotOpen,
    Stale,
    TooLarge,
    InvalidRange,
}

pub const MAX_SOURCE_CARD_QUOTE_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardAnchor {
    #[serde(flatten)]
    pub location: SourceCardAnchorLocation,
    pub quote: String,
}

/// A single unit keeps its original flat representation. A span records the
/// identity, revision, and selected range of every unit in document order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SourceCardAnchorLocation {
    Span { parts: Vec<SourceCardAnchorPart> },
    Single(SourceCardAnchorPart),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardAnchorPart {
    pub unit: String,
    pub revision: String,
    pub range: SourceRange,
}

impl SourceCardAnchor {
    pub fn parts(&self) -> &[SourceCardAnchorPart] {
        match &self.location {
            SourceCardAnchorLocation::Single(part) => std::slice::from_ref(part),
            SourceCardAnchorLocation::Span { parts } => parts,
        }
    }

    pub fn spans_units(&self) -> bool {
        matches!(self.location, SourceCardAnchorLocation::Span { .. })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceCardAnchorStatus {
    Current,
    #[default]
    NeedsCheck,
    Orphan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardDraft {
    pub id: String,
    pub anchor: SourceCardAnchor,
    pub text: String,
    #[serde(default)]
    pub status: SourceCardAnchorStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SourceCardDraftOp {
    Load,
    Add { generation: u64, anchor: SourceCardAnchor, text: String },
    Edit { id: String, previous: String, text: String },
    Delete { id: String, previous: String },
    Reanchor { id: String, previous: SourceCardAnchor, generation: u64, anchor: SourceCardAnchor },
    Send { expected: Vec<SourceCardDraft> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceCardDraftIssue {
    Unavailable,
    Stale,
    Invalid,
    NoThread,
    Conflict,
    Storage,
    Send,
}
