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
    /// Ordered by claim. Continues after items on the same revision and cursor.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub review_needed: Vec<ReviewRow>,
    pub issues: Vec<LiteratureIssue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
}

/// A read-only checklist. Classification and historical reviews cannot establish
/// an independent review of the current claim or confirm an edition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewRow {
    Claim {
        id: String,
        classification: EvidenceClass,
        /// Unlike citation sites these paths are registered-project relative.
        target: CitationLocation,
    },
    Evidence {
        role: EvidenceRole,
        record: String,
        source: String,
        target: CitationLocation,
        location: Option<String>,
        record_release: Option<String>,
        source_release: Option<String>,
        state: Option<String>,
        /// Missing for other evidence of the same claim, including counterevidence.
        matched_by: Option<LiteratureMatch>,
        cited_release: Option<String>,
        /// Opaque identity of the record and its edition context.
        revision: String,
    },
    Search {
        id: String,
        revision: String,
        counts: SelectionCounts,
    },
    Dependent {
        id: String,
        via: String,
        target: CitationLocation,
        anchor: Option<String>,
        excerpt: Option<Excerpt>,
        run: Option<SavedRun>,
    },
    Unavailable {
        path: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceClass {
    Conflict,
    Single,
    Multiple,
    Unsupported,
}

/// Compares only the edition labels on an evidence edge. Agreement does
/// not establish work identity, source validity or independent review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseComparison {
    Match,
    Changed,
    Unknown,
}

impl ReviewRow {
    /// A known difference is useful even if the third label is absent.
    /// A match requires every applicable label, including the recorded basis.
    pub fn release_comparison(&self) -> ReleaseComparison {
        let Self::Evidence {
            record_release,
            source_release,
            matched_by,
            cited_release,
            ..
        } = self
        else {
            return ReleaseComparison::Unknown;
        };
        let labels = [record_release, source_release]
            .into_iter()
            .chain(matched_by.map(|_| cited_release));
        let mut first = None;
        let mut result = ReleaseComparison::Match;
        for label in labels {
            let Some(label) = label.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                result = ReleaseComparison::Unknown;
                continue;
            };
            if first.is_some_and(|previous| previous != label) {
                return ReleaseComparison::Changed;
            }
            first = Some(label);
        }
        result
    }

    pub fn release_discrepancy(&self) -> bool {
        self.release_comparison() == ReleaseComparison::Changed
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionCounts {
    pub hits: usize,
    /// Legacy closure counts key presence, including incomplete decisions.
    pub screened: usize,
    pub included: usize,
    pub excluded: usize,
    pub outside: usize,
    pub duplicates: usize,
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Excerpt {
    pub path: String,
    pub first_line: usize,
    pub last_line: usize,
    pub sha256: String,
    pub citation: String,
    /// None if the saved manuscript cannot supply the specified lines.
    pub target: Option<CitationLocation>,
    pub changed: bool,
}

/// Display metadata only. No command, environment, log or execution handle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SavedRun {
    Missing,
    Invalid,
    Recorded {
        date: String,
        exit: i32,
        stdout_fp: String,
        files: Vec<(String, Option<String>)>,
        definition_changed: bool,
        revision: String,
    },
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
