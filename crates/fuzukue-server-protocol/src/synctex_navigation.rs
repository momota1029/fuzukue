//! SyncTeX navigation for a single PDF build.

use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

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
