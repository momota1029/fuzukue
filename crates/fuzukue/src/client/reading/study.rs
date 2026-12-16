//! Data only. Never resolve file names, markup, commands or URLs from the JSON.
use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
    sync::Arc,
};

use anyhow::{ensure, Context, Result};
use serde::Deserialize;

use super::Anchor;

#[derive(Debug)]
pub(crate) struct Paragraph {
    pub section: String,
    pub title: String,
    pub id: String,
    pub page: usize,
    pub last_page: usize,
    pub y: Option<f32>,
    pub original: String,
    pub translation: String,
    pub explanation: String,
    pub notes: String,
    pub glossary: Arc<BTreeMap<String, String>>,
}

impl Paragraph {
    pub fn anchor(&self) -> Anchor {
        Anchor::Paragraph {
            page: self.page,
            section_id: self.section.clone(),
            paragraph_id: self.id.clone(),
        }
    }

    /// Byte ranges for GPUI. Prefer the longest term at a shared start.
    pub fn terms(&self, text: &str) -> Vec<(Range<usize>, String)> {
        let mut hits = Vec::new();
        let mut end = 0;
        for (at, _) in text.char_indices() {
            if at < end {
                continue;
            }
            if let Some(term) = self
                .glossary
                .keys()
                .filter(|key| text[at..].starts_with(key.as_str()))
                .max_by_key(|key| key.len())
            {
                end = at + term.len();
                hits.push((at..end, term.clone()));
            }
        }
        hits
    }
}

#[derive(Default, Debug)]
pub(crate) struct Study(pub Vec<Paragraph>, pub String);

#[derive(Deserialize, Default)]
#[serde(default)]
struct File {
    version: Option<u32>,
    #[serde(alias = "sha256")]
    source_sha256: Option<String>,
    title: String,
    glossary: Glossary,
    sections: Vec<Section>,
    paragraphs: Vec<Row>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Section {
    id: String,
    title: String,
    pages: Option<[usize; 2]>,
    page: Option<usize>,
    paragraphs: Vec<Row>,
    // reading-companion section.json
    translation: Vec<String>,
    lead: String,
    glossary: Glossary,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Row {
    id: String,
    page: Option<usize>,
    y: Option<f32>,
    #[serde(alias = "text")]
    original: String,
    translation: String,
    explanation: String,
    #[serde(alias = "note")]
    notes: String,
    glossary: Glossary,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Glossary {
    Map(BTreeMap<String, String>),
    Rows(Vec<Term>),
}

impl Default for Glossary {
    fn default() -> Self {
        Self::Rows(Vec::new())
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Term {
    Fields {
        term: String,
        #[serde(alias = "explanation")]
        definition: String,
    },
    Cells(Vec<String>),
}

impl Glossary {
    fn extend(self, base: &Arc<BTreeMap<String, String>>) -> Result<Arc<BTreeMap<String, String>>> {
        let mut out = base.clone();
        let mut add = |term: String, definition: String| -> Result<()> {
            ensure!(
                !term.trim().is_empty() && !definition.trim().is_empty(),
                "empty term"
            );
            Arc::make_mut(&mut out).insert(term, definition);
            Ok(())
        };
        match self {
            Self::Map(map) => {
                for (term, definition) in map {
                    add(term, definition)?;
                }
            }
            Self::Rows(rows) => {
                for term in rows {
                    match term {
                        Term::Fields { term, definition } => add(term, definition)?,
                        Term::Cells(cells) => {
                            let mut cells = cells.into_iter();
                            add(
                                cells.next().context("term")?,
                                cells.next().context("definition")?,
                            )?;
                        }
                    }
                }
            }
        }
        ensure!(out.len() <= 512, "glossary too large");
        Ok(out)
    }
}

impl Study {
    pub fn parse(json: &str, revision: &str) -> Result<Self> {
        let mut file: File = serde_json::from_str(json)?;
        ensure!(file.version.unwrap_or(1) == 1, "unsupported study version");
        ensure!(
            file.source_sha256
                .as_deref()
                .is_none_or(|hash| hash == revision),
            "study revision mismatch"
        );
        if !file.paragraphs.is_empty() {
            ensure!(file.sections.is_empty(), "ambiguous paragraph order");
            file.sections.push(Section {
                id: "1".into(),
                title: file.title,
                paragraphs: file.paragraphs,
                ..Default::default()
            });
        }
        let global = file.glossary.extend(&Arc::default())?;
        let mut paragraphs = Vec::new();
        let mut sections = HashSet::new();
        for (index, mut section) in file.sections.into_iter().enumerate() {
            let section_id = if section.id.is_empty() {
                (index + 1).to_string()
            } else {
                section.id
            };
            ensure!(
                !section_id.trim().is_empty() && sections.insert(section_id.clone()),
                "invalid section id"
            );
            let page = section.page.unwrap_or(1);
            let [first, last] = section.pages.unwrap_or([page, page]);
            ensure!(first > 0 && first <= last, "invalid page range");
            ensure!(
                section_id.len() <= 256 && section.title.len() <= 1024,
                "section metadata too long"
            );
            let glossary = section.glossary.extend(&global)?;
            if section.paragraphs.is_empty() {
                section.paragraphs = section
                    .translation
                    .into_iter()
                    .enumerate()
                    .map(|(index, translation)| Row {
                        translation,
                        explanation: if index == 0 {
                            std::mem::take(&mut section.lead)
                        } else {
                            String::new()
                        },
                        ..Default::default()
                    })
                    .collect();
            }
            let mut ids = HashSet::new();
            for (i, row) in section.paragraphs.into_iter().enumerate() {
                let id = if row.id.is_empty() {
                    (i + 1).to_string()
                } else {
                    row.id
                };
                ensure!(
                    !id.trim().is_empty() && ids.insert(id.clone()),
                    "invalid paragraph id"
                );
                let page = row.page.unwrap_or(first);
                ensure!(
                    page > 0 && (section.pages.is_none() || (first..=last).contains(&page)),
                    "invalid paragraph page"
                );
                ensure!(
                    row.y.is_none_or(|y| (0.0..=1.0).contains(&y)),
                    "invalid vertical offset"
                );
                ensure!(
                    !row.translation.is_empty()
                        || !row.explanation.is_empty()
                        || !row.notes.is_empty(),
                    "empty paragraph"
                );
                paragraphs.push(Paragraph {
                    id,
                    section: section_id.clone(),
                    title: section.title.clone(),
                    page,
                    last_page: if row.page.is_some() { page } else { last },
                    y: row.y,
                    original: row.original,
                    translation: row.translation,
                    explanation: row.explanation,
                    notes: row.notes,
                    glossary: row.glossary.extend(&glossary)?,
                });
            }
        }
        ensure!(!paragraphs.is_empty(), "empty study");
        use sha2::{Digest, Sha256};
        Ok(Self(
            paragraphs,
            format!("{:x}", Sha256::digest(json.as_bytes())),
        ))
    }

    /// Preserve an explicit choice among paragraphs sharing a page.
    pub fn on_page(&self, current: Option<usize>, page: usize, y: Option<f32>) -> Option<usize> {
        let contains = |p: &Paragraph| (p.page..=p.last_page).contains(&page);
        if let Some(y) = y {
            if let Some((i, _)) = self
                .0
                .iter()
                .enumerate()
                .filter(|(_, p)| p.page == page && p.y.is_some_and(|top| top <= y))
                .max_by(|(_, a), (_, b)| a.y.unwrap_or(0.).total_cmp(&b.y.unwrap_or(0.)))
            {
                return Some(i);
            }
        }
        current
            .filter(|&i| self.0.get(i).is_some_and(|p| p.page == page) && y.is_none())
            .or_else(|| self.0.iter().position(|p| p.page == page))
            .or_else(|| self.0.iter().position(contains))
    }

    /// Split only where the actual original text matches, in source order.
    /// Retain unannotated content, including headers and whitespace.
    pub fn text_ranges(&self, text: &str) -> Result<Vec<Range<usize>>> {
        let mut end = 0;
        self.0
            .iter()
            .map(|p| {
                ensure!(!p.original.trim().is_empty(), "missing original");
                let start = end + text[end..].find(&p.original).context("original mismatch")?;
                end = start + p.original.len();
                Ok(start..end)
            })
            .collect()
    }
}
