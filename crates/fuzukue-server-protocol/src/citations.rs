//! Citation paths are relative to the host-resolved manuscript root.
//! Ranges are half-open UTF-8 byte offsets in the named saved file.

use crate::DocumentRange;
use serde::{Deserialize, Serialize};

/// Enable only once search and diagnostics are implemented.
pub const IMPLEMENTED: bool = true;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationMatch {
    /// Exact case-sensitive citation key.
    pub key: String,
    /// Title as stored, or null if absent.
    pub title: Option<String>,
    /// Author names in bibliography order, empty if unknown.
    pub authors: Vec<String>,
    /// Year as text (including non-numeric values), or null if absent.
    pub year: Option<String>,
    /// Path of the defining bibliography file.
    pub bib_file: String,
    /// Byte span of the whole bibliography entry, including its delimiters.
    pub span: DocumentRange,
    /// Absent on connections without citation_locations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<CitationUsage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationUsage {
    /// Occurrences of this key in text, excluding all \nocite directives.
    pub count: usize,
    pub listed: bool,
    /// When true, count is for the ambiguous key, not a unique attribution.
    pub ambiguous: bool,
    /// Search also suggests entries outside the manuscript's bibliographies.
    pub declared: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationLocation {
    pub file: String,
    pub revision: String,
    /// One-based line and Unicode scalar column.
    pub line: usize,
    pub column: usize,
    /// Just the key (or the star in a wildcard listing).
    pub range: DocumentRange,
    pub preview: String,
    pub listed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationLocations {
    /// Entry file of the requested document, relative to the manuscript directory.
    pub root: String,
    /// One path per definition. Empty for unresolved keys, multiple for duplicates.
    pub definitions: Vec<String>,
    pub locations: Vec<CitationLocation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndefinedCitation {
    /// Cited key with no definition.
    pub key: String,
    /// Path of the citing source file.
    pub file: String,
    /// Byte range of just this key at the citation site.
    pub range: DocumentRange,
    /// One-based line of the key in the saved file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// One-based column in Unicode scalar values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnusedCitation {
    /// Defined key with no citation.
    pub key: String,
    /// Path of the defining bibliography file.
    pub bib_file: String,
    /// Byte range of just the key in the entry header.
    pub range: DocumentRange,
    /// One-based line of the key in the saved file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationDiagnostics {
    /// One diagnostic per unresolved occurrence.
    pub undefined: Vec<UndefinedCitation>,
    /// One diagnostic per unreferenced definition.
    pub unused: Vec<UnusedCitation>,
}

/// One page of the read-only projection for a unique, cited definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationLiterature {
    pub revision: String,
    pub items: Vec<LiteratureItem>,
    pub issues: Vec<LiteratureIssue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiteratureItem {
    /// One evidence edge. A match never establishes edition identity.
    Claim {
        id: String,
        statement: String,
        role: EvidenceRole,
        record: String,
        source: String,
        matched_by: LiteratureMatch,
        location: Option<String>,
        record_release: Option<String>,
        source_release: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cited_release: Option<String>,
        review: Option<ReviewProvenance>,
    },
    /// A TeX member contains this citation. No support relation is implied.
    Correspondence { group: String, members: Vec<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceRole {
    Supports,
    Against,
    Null,
    Context,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiteratureMatch {
    Bibkey,
    Doi,
    Arxiv,
}

/// An old review is historical metadata only. No live review status is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewProvenance {
    pub reviewer: Option<String>,
    pub date: Option<String>,
    pub result: Option<String>,
    pub report: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiteratureIssue {
    UnsupportedStore,
    InvalidStore,
    ConcurrentHeads,
    InvalidPool { path: String },
    LimitExceeded,
}
