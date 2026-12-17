//! A selection in a saved artifact. A reference never grants access.
//! Resolve the scoped identity under a fresh grant before checking the bytes.
//! Use [`SourceReference::decode`] for untrusted JSON. See docs/source-reference.md.
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use fuzukue_server_protocol::source_reference::{SourceLocation, SourceReference};
//!
//! let saved = "1. 概要\n".as_bytes();
//! let location = SourceLocation::Utf8Span { bytes: [3, 9].try_into()? };
//! let selection = SourceReference::new("project_A", "note_7", saved, location)?;
//! let frame = serde_json::to_vec(&selection)?;
//! let received = SourceReference::decode(&frame)?;
//!
//! // Use only the snapshot obtained after a fresh access check.
//! assert_eq!(received.utf8_selection(saved), Some("概要"));
//! assert_eq!(received.utf8_selection("2. 概要\n".as_bytes()), None);
//! # Ok(())
//! # }
//! ```

use crate::{synctex_navigation::deserialize_sha256, PageFraction};
use serde::{
    de::{value::MapAccessDeserializer, Error, MapAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use sha2::{Digest, Sha256};
use std::{fmt, marker::PhantomData, num::NonZeroU32, ops::Range};

pub const SOURCE_REFERENCE_VERSION: u8 = 1;
pub const MAX_SOURCE_REFERENCE_JSON_BYTES: usize = 16 * 1024;

/// A case-sensitive token of 1–128 ASCII letters, digits, underscores or hyphens.
/// Only the assigning resolver knows its meaning. Never interpret it as a path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct SourceId(String);

impl TryFrom<String> for SourceId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        if !(1..=128).contains(&id.len())
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err("invalid opaque source identifier");
        }
        Ok(Self(id))
    }
}

impl SourceId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `[left, top, right, bottom]` on the intrinsically rotated CropBox.
/// Fractions increase rightwards and downwards from the upper left.
/// Undo all viewer transforms before capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "[f64; 4]")]
pub struct PdfRegion([PageFraction; 4]);

impl TryFrom<[f64; 4]> for PdfRegion {
    type Error = &'static str;

    fn try_from(edges: [f64; 4]) -> Result<Self, Self::Error> {
        // Check before rounding to PageFraction. A value just above 1 can round to 1.
        if !edges.iter().all(|edge| (0.0..=1.0).contains(edge)) {
            return Err("PDF region outside the page");
        }
        let [left, top, right, bottom] = edges.map(|v| PageFraction::try_from(v as f32));
        [left?, top?, right?, bottom?].try_into()
    }
}

impl TryFrom<[PageFraction; 4]> for PdfRegion {
    type Error = &'static str;

    fn try_from(edges: [PageFraction; 4]) -> Result<Self, Self::Error> {
        let [left, top, right, bottom] = edges.map(f32::from);
        if left >= right || top >= bottom {
            return Err("expected a nonempty PDF region");
        }
        Ok(Self(edges))
    }
}

impl PdfRegion {
    pub fn edges(self) -> [PageFraction; 4] {
        self.0
    }

    /// Both boxes are `[x_min, y_min, x_max, y_max]` in unrotated PDF user
    /// space (y increases upwards). Supply the page's clockwise `/Rotate` in degrees.
    pub fn from_pdf_rect(
        crop_box: [f64; 4],
        rotate: i32,
        rect: [f64; 4],
    ) -> Result<Self, &'static str> {
        let normalize = |min: f64, max: f64, start: f64, end: f64| {
            let size = max - min;
            if !(size.is_finite() && min <= start && start < end && end <= max) {
                return Err("expected a rectangle inside the CropBox");
            }
            Ok(((start - min) / size, (end - min) / size))
        };
        let [x0, y0, x1, y1] = crop_box;
        let [left, bottom, right, top] = rect;
        let (left, right) = normalize(x0, x1, left, right)?;
        let (bottom, top) = normalize(y0, y1, bottom, top)?;
        let edges = match rotate.rem_euclid(360) {
            0 => [left, 1.0 - top, right, 1.0 - bottom],
            90 => [bottom, left, top, right],
            180 => [1.0 - right, bottom, 1.0 - left, top],
            270 => [1.0 - top, 1.0 - right, 1.0 - bottom, 1.0 - left],
            _ => return Err("expected a multiple of 90 degrees"),
        };
        edges.try_into()
    }
}

/// A nonempty, zero-based, half-open byte range. Boundaries require the saved text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "[u32; 2]")]
pub struct Utf8Span([u32; 2]);

impl TryFrom<[u32; 2]> for Utf8Span {
    type Error = &'static str;

    fn try_from([start, end]: [u32; 2]) -> Result<Self, Self::Error> {
        if start >= end {
            return Err("expected a nonempty UTF-8 span");
        }
        Ok(Self([start, end]))
    }
}

impl Utf8Span {
    pub fn range(self) -> Range<usize> {
        self.0[0] as usize..self.0[1] as usize
    }

    fn select(self, saved: &[u8]) -> Option<&str> {
        std::str::from_utf8(saved).ok()?.get(self.range())
    }
}

/// PDF pages are one-based. Section, slide and item IDs must survive reordering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceLocation {
    PdfPage { page: NonZeroU32 },
    PdfRegion { page: NonZeroU32, bounds: PdfRegion },
    Utf8Span { bytes: Utf8Span },
    StudySection { section: SourceId },
    Slide { slide: SourceId },
    SlideItem { slide: SourceId, item: SourceId },
}

/// One frozen location. The digest covers the entire saved artifact, including
/// original line endings. No text, local locator, or authority travels with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceReference(#[serde(deserialize_with = "object")] ReferenceV1);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReferenceV1 {
    #[serde(deserialize_with = "version")]
    version: u8,
    scope: SourceId,
    source: SourceId,
    #[serde(deserialize_with = "deserialize_sha256")]
    sha256: String,
    #[serde(deserialize_with = "object")]
    location: SourceLocation,
}

// Derived structs and internally tagged enums can also accept positional arrays.
// Require named fields without collecting a JSON Value, which loses duplicate keys.
fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(de: D) -> Result<T, D::Error> {
    struct Object<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
        type Value = T;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a source reference or location object")
        }

        fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }

    de.deserialize_map(Object(PhantomData))
}

fn version<'de, D: Deserializer<'de>>(de: D) -> Result<u8, D::Error> {
    match u8::deserialize(de)? {
        SOURCE_REFERENCE_VERSION => Ok(SOURCE_REFERENCE_VERSION),
        _ => Err(D::Error::custom("unsupported source reference version")),
    }
}

fn digest(saved: &[u8]) -> String {
    format!("{:x}", Sha256::digest(saved))
}

impl SourceReference {
    /// Capture the exact authorized bytes. The caller checks page and ID existence.
    pub fn new(
        scope: impl Into<String>,
        source: impl Into<String>,
        saved: &[u8],
        location: SourceLocation,
    ) -> Result<Self, &'static str> {
        let scope = SourceId::try_from(scope.into())?;
        let source = SourceId::try_from(source.into())?;
        if let SourceLocation::Utf8Span { bytes } = &location {
            bytes.select(saved).ok_or("invalid UTF-8 selection")?;
        }
        Ok(Self(ReferenceV1 {
            version: SOURCE_REFERENCE_VERSION,
            scope,
            source,
            sha256: digest(saved),
            location,
        }))
    }

    /// Check the entire frame before parsing. Plain Serde cannot bound input bytes.
    pub fn decode(json: &[u8]) -> serde_json::Result<Self> {
        if json.len() > MAX_SOURCE_REFERENCE_JSON_BYTES {
            return Err(serde_json::Error::custom("source reference exceeds 16 KiB"));
        }
        serde_json::from_slice(json)
    }

    pub fn scope(&self) -> &str {
        self.0.scope.as_str()
    }

    pub fn source(&self) -> &str {
        self.0.source.as_str()
    }

    pub fn sha256(&self) -> &str {
        &self.0.sha256
    }

    pub fn location(&self) -> &SourceLocation {
        &self.0.location
    }

    /// Check the saved edition only. The resolver still checks identity and access.
    pub fn matches_revision(&self, saved: &[u8]) -> bool {
        self.sha256() == digest(saved)
    }

    /// Only use with freshly authorized bytes for this exact scoped source.
    pub fn utf8_selection<'a>(&self, saved: &'a [u8]) -> Option<&'a str> {
        let SourceLocation::Utf8Span { bytes } = self.location() else {
            return None;
        };
        if !self.matches_revision(saved) {
            return None;
        }
        bytes.select(saved)
    }
}
