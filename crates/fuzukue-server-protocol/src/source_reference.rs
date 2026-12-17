//! Versioned research coordinates. A reference is data, never a read grant.

use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

use crate::PageFraction;

pub const SOURCE_REFERENCE_VERSION: u8 = 1;
pub const MAX_SOURCE_REFERENCE_JSON_BYTES: usize = 16 * 1024;
pub const MAX_SOURCE_EXCERPT_BYTES: usize = 1024;
const MAX_LABEL_BYTES: usize = 256;

/// Project identity without transmitting host names, path spellings or workspace IDs.
pub fn project_scope(locator: &crate::DocumentLocator) -> String {
    let mut hash = Sha256::new();
    hash.update((locator.toryo_id.len() as u64).to_be_bytes());
    hash.update(locator.toryo_id.as_bytes());
    hash.update(locator.root_id.as_bytes());
    format!("{:x}", hash.finalize())
}

/// Opaque, grant-local keys. Colons support existing logical IDs and labels.
pub fn valid_source_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_LABEL_BYTES
        && !matches!(id, "." | "..")
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

fn valid_heading(heading: &str) -> bool {
    !heading.is_empty()
        && heading == heading.trim()
        && heading.len() <= MAX_LABEL_BYTES
        && !heading
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Pdf,
    Text,
    Literature,
    Method,
    Writing,
    Book,
    Slide,
    Study,
}

impl SourceKind {
    pub fn accepts(self, locator: &SourceLocator) -> bool {
        use SourceLocator::*;
        match self {
            Self::Pdf => matches!(locator, PdfPage { .. }),
            Self::Text => matches!(locator, Utf8Span { .. }),
            Self::Literature => matches!(
                locator,
                Card { .. }
                    | Evidence {
                        on: None,
                        field: None | Some(EvidenceField::Text | EvidenceField::Finding),
                        ..
                    }
            ),
            Self::Method => matches!(locator, Card { .. } | Question { .. }),
            Self::Writing | Self::Book => matches!(locator, Card { .. }),
            Self::Slide => {
                matches!(locator, Slide { .. } | Question { .. })
                    || matches!(locator, Evidence { field, .. } if study_field(*field))
            }
            Self::Study => {
                matches!(locator, Section { .. })
                    || matches!(locator, Evidence { field, on: None, .. } if study_field(*field))
            }
        }
    }
}

fn study_field(field: Option<EvidenceField>) -> bool {
    matches!(
        field,
        None | Some(EvidenceField::Quote | EvidenceField::Original | EvidenceField::Translation)
    )
}

/// Fractions of the displayed page measured from the upper-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfRegion {
    pub left: PageFraction,
    pub top: PageFraction,
    pub right: PageFraction,
    pub bottom: PageFraction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlideItem {
    pub slide: String,
    pub item: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceField {
    Text,
    Finding,
    Quote,
    Original,
    Translation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceLocator {
    PdfPage {
        page: std::num::NonZeroU32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<PdfRegion>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        figure: Option<String>,
    },
    /// Half-open byte range in the exact UTF-8 revision.
    Utf8Span {
        start: u32,
        end: u32,
    },
    Section {
        id: String,
    },
    Card {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        section: Option<String>,
    },
    Question {
        id: String,
    },
    Slide {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
    },
    Evidence {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<EvidenceField>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<SlideItem>,
    },
}

impl SourceLocator {
    /// Whether the locator names a text selection. The binding and source
    /// permissions still determine whether that selection can be disclosed.
    pub fn names_excerpt(&self) -> bool {
        matches!(
            self,
            Self::Utf8Span { .. }
                | Self::Section { .. }
                | Self::Card {
                    section: Some(_),
                    ..
                }
                | Self::Question { .. }
                | Self::Slide { item: Some(_), .. }
                | Self::Evidence { field: Some(_), .. }
        )
    }

    pub fn is_valid(&self) -> bool {
        match self {
            Self::PdfPage { region, figure, .. } => {
                region.is_none_or(|r| {
                    f32::from(r.left) < f32::from(r.right) && f32::from(r.top) < f32::from(r.bottom)
                }) && figure.as_deref().is_none_or(valid_heading)
            }
            Self::Utf8Span { start, end } => start < end,
            Self::Section { id } | Self::Question { id } => valid_source_id(id),
            Self::Card { id, section } => {
                valid_source_id(id) && section.as_deref().is_none_or(valid_heading)
            }
            Self::Slide { id, item } => {
                valid_source_id(id) && item.as_deref().is_none_or(valid_source_id)
            }
            Self::Evidence { id, on, .. } => {
                valid_source_id(id)
                    && on
                        .as_ref()
                        .is_none_or(|at| valid_source_id(&at.slide) && valid_source_id(&at.item))
            }
        }
    }

    pub fn utf8_selection<'a>(&self, text: &'a str) -> Option<&'a str> {
        match *self {
            Self::Utf8Span { start, end } if start < end => text.get(start as usize..end as usize),
            _ => None,
        }
    }
}

/// Lowercase SHA-256 of the exact authorized artifact bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct SourceRevision(String);

impl SourceRevision {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self(format!("{:x}", Sha256::digest(bytes)))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SourceRevision {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() == 64
            && value
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            Ok(Self(value))
        } else {
            Err("invalid source revision")
        }
    }
}

/// The host binds the opaque (scope, source) pair to a document or artifact.
/// Locators and any cached excerpt require fresh authorization before use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceReference(ReferenceV1);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReferenceV1 {
    version: u8,
    scope: String,
    source: String,
    kind: SourceKind,
    revision: SourceRevision,
    locator: SourceLocator,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    excerpt: Option<String>,
}

impl SourceReference {
    pub fn new(
        scope: String,
        source: String,
        kind: SourceKind,
        revision: SourceRevision,
        locator: SourceLocator,
        excerpt: Option<String>,
    ) -> Result<Self, &'static str> {
        Self::checked(ReferenceV1 {
            version: SOURCE_REFERENCE_VERSION,
            scope,
            source,
            kind,
            revision,
            locator,
            excerpt,
        })
    }

    fn checked(wire: ReferenceV1) -> Result<Self, &'static str> {
        if wire.version != SOURCE_REFERENCE_VERSION {
            return Err("unsupported source reference version");
        }
        if !valid_source_id(&wire.scope) || !valid_source_id(&wire.source) {
            return Err("invalid source identity");
        }
        if !wire.kind.accepts(&wire.locator) || !wire.locator.is_valid() {
            return Err("invalid source locator");
        }
        if wire.excerpt.as_deref().is_some_and(|text| {
            !wire.locator.names_excerpt()
                || text.trim().is_empty()
                || text.len() > MAX_SOURCE_EXCERPT_BYTES
                || text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
        }) {
            return Err("invalid source excerpt");
        }
        Ok(Self(wire))
    }

    pub fn scope(&self) -> &str {
        &self.0.scope
    }

    pub fn source(&self) -> &str {
        &self.0.source
    }

    pub fn kind(&self) -> SourceKind {
        self.0.kind
    }

    pub fn revision(&self) -> &SourceRevision {
        &self.0.revision
    }

    pub fn locator(&self) -> &SourceLocator {
        &self.0.locator
    }

    pub fn excerpt(&self) -> Option<&str> {
        self.0.excerpt.as_deref()
    }
}

impl<'de> Deserialize<'de> for SourceReference {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::checked(ReferenceV1::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}
