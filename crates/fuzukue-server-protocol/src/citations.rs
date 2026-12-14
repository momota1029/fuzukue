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
