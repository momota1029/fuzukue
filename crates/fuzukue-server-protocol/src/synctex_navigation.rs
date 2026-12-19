//! SyncTeX navigation for a single PDF build.

use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Conventional TeX output directories directly below the manuscript.
pub const TEX_OUTPUT_DIRS: [&str; 3] = ["output", "out", "build"];

impl crate::DocumentLocator {
    /// A custom association may only name a TeX document in a containing
    /// folder on this host. Toryo also verifies the canonical paths and index.
    pub fn is_manuscript_output(&self, source: &Self) -> bool {
        if self.toryo_id != source.toryo_id
            || self.root_id != source.root_id
            || !source.relative_path.to_ascii_lowercase().ends_with(".tex")
            || !self.relative_path.to_ascii_lowercase().ends_with(".pdf")
            || source.relative_path.contains(['\\', '\0'])
            || source
                .relative_path
                .split('/')
                .any(|p| matches!(p, "." | ".."))
        {
            return false;
        }
        let prefix = source
            .relative_path
            .rfind('/')
            .map_or("", |i| &source.relative_path[..=i]);
        if self.root_id == crate::ENVIRONMENT_DOCUMENT_ROOT
            && (!crate::is_environment_path(prefix) || prefix == "/" || prefix.ends_with(":/"))
        {
            return false;
        }
        self.relative_path.strip_prefix(prefix).is_some_and(|tail| {
            !tail.contains(['\\', ':', '\0'])
                && tail.split('/').all(|p| !matches!(p, "" | "." | ".."))
        })
    }
}

/// The client and host must use the same base for environment-relative
/// SyncTeX paths. Project paths always remain relative to the workspace.
pub fn manuscript_base(pdf: &Path) -> Option<&Path> {
    let dir = pdf.parent()?;
    let base = if let Some(entries) = dir.ancestors().find(|p| p.ends_with("build/entries")) {
        entries.parent()?.parent()?
    } else if TEX_OUTPUT_DIRS.iter().any(|name| dir.ends_with(name)) {
        dir.parent()?
    } else {
        dir
    };
    // A directory name alone is insufficient to infer an entire volume.
    // Locators may use drive letters even when the client runs on Unix.
    let volume = base.parent().is_none() || base.to_str().is_some_and(|s| s.ends_with(':'));
    Some(if volume && !base.as_os_str().is_empty() {
        dir
    } else {
        base
    })
}

/// Enable only once both directions and the build metadata are implemented.
pub const IMPLEMENTED: bool = true;

/// A pair from one completed build. Never infer this from file timestamps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfRevision {
    /// Lowercase SHA-256 of the exact PDF bytes, matching FileChunk.revision.
    #[serde(deserialize_with = "deserialize_sha256")]
    pub pdf_sha256: String,
    /// Lowercase SHA-256 of the exact sidecar bytes (compressed if .gz).
    #[serde(deserialize_with = "deserialize_sha256")]
    pub synctex_sha256: String,
}

pub(crate) fn deserialize_sha256<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(serde::de::Error::custom(
            "expected a lowercase SHA-256 digest",
        ));
    }
    Ok(value)
}

impl PdfRevision {
    /// The host must obtain both artifacts from the same build snapshot.
    pub fn from_build(pdf: &[u8], synctex: &[u8]) -> Self {
        Self {
            pdf_sha256: format!("{:x}", Sha256::digest(pdf)),
            synctex_sha256: format!("{:x}", Sha256::digest(synctex)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCard {
    /// Deck-scoped card ID, including its namespace for external cards.
    pub id: String,
    /// Source part name, e.g. "body" or "proof".
    pub part: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfSourceLocation {
    /// Source path relative to the host-resolved manuscript root.
    pub file: String,
    /// One-based source line.
    pub line: u64,
    /// One-based UTF-8 byte column if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u64>,
    /// Original card and part if the source map identifies both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<SourceCard>,
    /// The build no longer matches the request. Discard the location.
    pub stale: bool,
}

/// A finite normalized PDF coordinate or extent, encoded as a JSON number.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "f32")]
pub struct PageFraction(f32);

impl TryFrom<f32> for PageFraction {
    type Error = &'static str;

    fn try_from(value: f32) -> Result<Self, Self::Error> {
        if (0.0..=1.0).contains(&value) {
            Ok(Self(value))
        } else {
            Err("expected a page fraction between 0 and 1")
        }
    }
}

impl From<PageFraction> for f32 {
    fn from(value: PageFraction) -> Self {
        value.0
    }
}

// All constructors reject NaN, so equality is reflexive.
impl Eq for PageFraction {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourcePdfLocation {
    /// Zero-based PDF page.
    pub page: usize,
    /// Horizontal fraction of page width from the left, in [0, 1].
    pub x: PageFraction,
    /// Vertical fraction of page height from the top, in [0, 1].
    pub y: PageFraction,
    /// Optional highlight width as a fraction of the page width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<PageFraction>,
    /// Optional highlight height as a fraction of the page height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<PageFraction>,
    /// The build no longer matches the request. Discard the location.
    pub stale: bool,
}
