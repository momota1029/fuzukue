//! Client-private reading records. All page numbers here and in study files
//! are one-based. Only the PDF view adapter uses zero-based page indices.
pub(crate) mod slides;
pub(crate) mod supplements;
mod study;

use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Result};
use fuzukue_server_protocol::DocumentLocator;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) use study::{Paragraph, Study};

/// A document id can be reissued. Keep the portable locator and the hash
/// verified by DocumentFile::read together for later source references.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Source {
    pub locator: DocumentLocator,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Anchor {
    Quote {
        page: usize,
        quote: String,
        occurrence: usize,
    },
    Area {
        page: usize,
        rect: [f32; 4],
    },
    Paragraph {
        page: usize,
        section_id: String,
        paragraph_id: String,
    },
}

impl Anchor {
    pub fn page(&self) -> usize {
        match self {
            Self::Quote { page, .. } | Self::Area { page, .. } | Self::Paragraph { page, .. } => {
                *page
            }
        }
    }

    fn valid(&self) -> bool {
        self.page() > 0
            && match self {
                Self::Quote { quote, .. } => !quote.trim().is_empty(),
                Self::Area {
                    rect: [x, y, w, h], ..
                } => {
                    *x >= 0.
                        && *y >= 0.
                        && *w > 0.
                        && *h > 0.
                        && x + w <= 1.00001
                        && y + h <= 1.00001
                }
                Self::Paragraph {
                    section_id,
                    paragraph_id,
                    ..
                } => !section_id.trim().is_empty() && !paragraph_id.trim().is_empty(),
            }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Color {
    #[default]
    Yellow,
    Green,
    Blue,
    Pink,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Annotation {
    pub id: u64,
    pub anchor: Anchor,
    pub color: Color,
    pub note: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Notebook {
    version: u8,
    pub source: Source,
    pub entries: Vec<Annotation>,
}

impl Notebook {
    fn path(profile: &Path, source: &Source) -> Result<PathBuf> {
        let hash = Sha256::digest(serde_json::to_vec(source)?);
        Ok(profile.join("reading").join(format!("{hash:x}.json")))
    }

    pub fn load(profile: &Path, source: &Source) -> Result<Self> {
        let bytes = match fs::read(Self::path(profile, source)?) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                return Ok(Self {
                    version: 1,
                    source: source.clone(),
                    entries: Vec::new(),
                })
            }
            Err(err) => return Err(err.into()),
        };
        let saved: Self = serde_json::from_slice(&bytes)?;
        ensure!(
            saved.version == 1 && &saved.source == source,
            "unexpected reading record"
        );
        let mut ids = HashSet::new();
        ensure!(
            saved
                .entries
                .iter()
                .all(|entry| entry.anchor.valid() && ids.insert(entry.id)),
            "invalid annotation"
        );
        Ok(saved)
    }

    pub fn find(&self, anchor: &Anchor) -> Option<&Annotation> {
        self.entries.iter().find(|entry| &entry.anchor == anchor)
    }

    /// Merge disjoint edits from the other pane. Reject conflicting changes
    /// and unreadable data instead of replacing somebody's saved notes.
    pub fn edit(
        &mut self,
        profile: &Path,
        anchor: Anchor,
        change: Option<(Color, String)>,
    ) -> Result<()> {
        ensure!(anchor.valid(), "invalid reading anchor");
        let path = Self::path(profile, &self.source)?;
        fs::create_dir_all(path.parent().unwrap())?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.try_lock()?;
        let mut latest = Self::load(profile, &self.source)?;
        ensure!(
            self.find(&anchor) == latest.find(&anchor),
            "reading record changed"
        );
        match change {
            None => latest.entries.retain(|e| e.anchor != anchor),
            Some((color, note)) => {
                if let Some(entry) = latest.entries.iter_mut().find(|e| e.anchor == anchor) {
                    entry.color = color;
                    entry.note = note;
                } else {
                    // Keep ids exactly representable by JSON consumers.
                    let id = rand::random::<u64>() >> 11;
                    ensure!(!latest.entries.iter().any(|e| e.id == id), "duplicate id");
                    latest.entries.push(Annotation {
                        id,
                        anchor,
                        color,
                        note,
                    });
                }
            }
        }
        crate::preferences::save(&path, &latest)?;
        *self = latest;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
