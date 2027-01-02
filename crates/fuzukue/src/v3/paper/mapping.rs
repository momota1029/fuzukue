//! Source positions travel independently of the glyphs. A visually identical
//! revision (for example, an inserted comment) can move every byte offset.
use std::{ops::Range, sync::Arc};

use anyhow::{ensure, Result};
use serde::Deserialize;

#[derive(Clone, Default)]
pub(super) struct Map {
    file: Arc<str>,
    entries: Arc<Vec<Entry>>,
    page: usize,
    width: f32,
    height: f32,
}

#[derive(Clone, Debug)]
pub(super) struct Site {
    pub range: Range<usize>,
    pub kind: Kind,
    pub paragraph: usize,
    pub row: usize,
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

impl Site {
    pub fn is_drawing(&self, source: &str) -> bool {
        self.kind == Kind::Embedding
            && source
                .get(self.range.clone())
                .is_some_and(|raw| raw.starts_with(r"\drawing("))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Literal,
    Spelling,
    Embedding,
}

#[derive(Deserialize)]
pub(super) struct SourceMap {
    file: Arc<str>,
    entries: Vec<Entry>,
}

#[derive(Clone, Deserialize)]
pub(super) struct Entry {
    file: Option<Arc<str>>,
    source: Range<usize>,
    kind: Kind,
    placement: Placement,
}

#[derive(Clone, Deserialize)]
struct Placement {
    #[serde(default)]
    bytes: Range<usize>,
    page: usize,
    #[serde(default)]
    paragraph: usize,
    #[serde(default)]
    row: usize,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
}

impl Map {
    pub fn new(map: SourceMap, page: usize, width: f32, height: f32) -> Self {
        Self {
            file: map.file,
            entries: Arc::new(map.entries),
            page,
            width,
            height,
        }
    }

    pub fn patch(
        &mut self,
        range: Range<usize>,
        items: Vec<Entry>,
        width: f32,
        height: f32,
    ) -> Result<()> {
        ensure!(
            self.entries.get(range.clone()).is_some(),
            "Invalid source map patch"
        );
        Arc::make_mut(&mut self.entries).splice(range, items);
        self.width = width;
        self.height = height;
        Ok(())
    }

    /// Coordinates are fractions of the rendered page, independent of zoom.
    /// Ranges are bytes of the actual editor text, including any BOM or CRLFs.
    pub fn for_source(&self, name: &str, text: &str) -> Vec<Site> {
        self.with_paragraph_bytes(name, text, &Offsets::new(text))
            .map(|(site, _)| site)
            .collect()
    }

    /// Paragraph bytes cover the rendered text, including generated prefixes.
    /// Keep them separate from the editor offsets and from the hit-test sites.
    pub(super) fn with_paragraph_bytes<'a>(
        &'a self,
        name: &'a str,
        text: &'a str,
        offsets: &'a Offsets,
    ) -> impl Iterator<Item = (Site, &'a Range<usize>)> + 'a {
        self.entries.iter().filter_map(move |e| {
            let p = &e.placement;
            if e.file.as_deref().unwrap_or(&self.file) != name || p.page != self.page {
                return None;
            }
            let range = offsets.original(e.source.start)?..offsets.original(e.source.end)?;
            if range.is_empty() || text.get(range.clone()).is_none() {
                return None;
            }
            Some((
                Site {
                    range,
                    kind: e.kind,
                    paragraph: p.paragraph,
                    row: p.row,
                    left: p.left / self.width,
                    right: p.right / self.width,
                    top: p.top / self.height,
                    bottom: p.bottom / self.height,
                },
                &p.bytes,
            ))
        })
    }
}

/// All pages in one revision share the same normalized source coordinates.
pub(super) struct Offsets {
    bom: usize,
    breaks: Vec<usize>,
    math: fuzukue_v3::math::Notation,
}

impl Offsets {
    pub(super) fn new(text: &str) -> Self {
        let bom = bom_len(text);
        let mut math =
            if text.contains("'$") || text.contains("\\wire(") || text.contains("\\place(") {
                fuzukue_v3::math::for_composer(&fuzukue_v3::layout::normalize(text))
            } else {
                Default::default()
            };
        // Only the replacement boundaries are used for hit testing.
        math.text = String::new();
        let mut breaks = Vec::new();
        for (i, _) in text[bom..].match_indices("\r\n") {
            breaks.push(i + 1 - breaks.len());
        }
        Self { bom, breaks, math }
    }
    fn original(&self, offset: usize) -> Option<usize> {
        let offset = self.math.original(offset)?;
        offset.checked_add(self.bom + self.breaks.partition_point(|&n| n <= offset))
    }
}

pub(crate) fn original_offset(text: &str) -> impl Fn(usize) -> Option<usize> {
    let offsets = Offsets::new(text);
    move |offset| offsets.original(offset)
}

fn bom_len(text: &str) -> usize {
    text.len() - text.trim_start_matches('\u{feff}').len()
}

/// The typesetter sees normalized UTF-8 and lowered quoted bindings. A caret
/// on an invisible initial BOM or between CR and LF has no visual extent.
pub(crate) fn preview_offset(text: &str, cursor: usize) -> Option<usize> {
    let before = text.get(..cursor)?;
    let cursor = if before.ends_with('\r') && text[cursor..].starts_with('\n') {
        cursor - 1
    } else {
        cursor.max(bom_len(text))
    };
    Some(normalized_range(text, cursor..cursor)?.start)
}

pub(super) fn normalized_range(text: &str, range: Range<usize>) -> Option<Range<usize>> {
    let bom = bom_len(text);
    let math = if text.contains("'$") || text.contains("\\wire(") || text.contains("\\place(") {
        fuzukue_v3::math::for_composer(&fuzukue_v3::layout::normalize(text))
    } else {
        Default::default()
    };
    let offset = |n| {
        let before = text.get(bom..n)?;
        if before.ends_with('\r') && text[n..].starts_with('\n') {
            return None;
        }
        math.lowered(before.len() - before.matches("\r\n").count())
    };
    if range.start > range.end {
        return None;
    }
    let first = offset(range.start)?;
    Some(
        first..if range.is_empty() {
            first
        } else {
            offset(range.end)?
        },
    )
}

pub(super) fn hit(sites: &[Site], x: f32, y: f32) -> Option<&Site> {
    sites
        .iter()
        .filter(|s| s.left <= x && x <= s.right && s.top <= y && y <= s.bottom)
        .min_by_key(|s| {
            (
                s.kind != Kind::Spelling,
                s.kind == Kind::Embedding,
                s.range.len(),
            )
        })
}

// Spaces remain valid keyboard and selection boundaries. A press on blank
// paper, including a whitespace-only cluster, should not start a new selection.
pub(super) fn press<'a>(text: &str, sites: &'a [Site], x: f32, y: f32) -> Option<&'a Site> {
    hit(sites, x, y).filter(|s| {
        text.get(s.range.clone())
            .is_some_and(|s| !s.trim().is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preview_positions_ignore_byte_order_marks_and_crlf_and_keep_utf8_boundaries() {
        let src = "\u{feff}\u{feff}前\r\n$mathcal(F) * alpha$\r\n後";
        assert_eq!(preview_offset(src, 0), Some(0));
        assert_eq!(preview_offset(src, 7), None);
        assert_eq!(
            preview_offset(src, src.find('\n').unwrap()),
            Some("前".len())
        );
        for key in ["前", "mathcal", "*", "alpha", "後"] {
            let original = src.find(key).unwrap();
            let n = preview_offset(src, original).unwrap();
            assert_eq!(original_offset(src)(n), Some(original));
        }
        assert_eq!(
            preview_offset(src, src.len()),
            Some(fuzukue_v3::layout::normalize(src).len())
        );
    }

    #[test]
    fn input_aliases_keep_their_source_positions() {
        // Only the BOM and line endings change. A byte in the middle of a
        // native math symbol still selects that exact byte in the source.
        let source = "\u{feff}前\r\n$mathcal(F) * alpha subset.eq ell$\r\n次";
        let rendered = "前\n$mathcal(F) * alpha subset.eq ell$\n次";
        assert_eq!(
            fuzukue_v3::math::for_composer(&fuzukue_v3::layout::normalize(source)).text,
            rendered
        );
        for key in ["mathcal", "F", "*", "alpha", "set.eq", "ell", "次"] {
            let i = source.find(key).unwrap();
            let j = rendered.find(key).unwrap();
            assert_eq!(
                normalized_range(source, i..i + key.len()),
                Some(j..j + key.len())
            );
            assert_eq!(original_offset(source)(j), Some(i));
            assert_eq!(original_offset(source)(j + key.len()), Some(i + key.len()));
        }
    }

    #[test]
    fn projects_only_the_active_file_and_preserves_clusters_across_normalization() {
        let text = "\u{feff}a\r\nあ\r\nb\rc";
        let entry = |a, b, kind| {
            json!({"kind":kind,"source":{"start":a,"end":b},
            "placement":{"page":1,"left":20,"right":40,"top":30,"bottom":60}})
        };
        let mut other = entry(0, 1, "literal");
        other["file"] = json!("other.yu");
        let wire = json!({"file":"main.yu","entries":[
            entry(0,9,"embedding"),entry(2,5,"literal"),entry(3,5,"literal"),other,
            entry(6,7,"spelling"),entry(8,9,"literal"),entry(0,100,"literal")
        ]});
        let map = Map::new(serde_json::from_value(wire).unwrap(), 1, 100., 300.);
        let sites = map.for_source("main.yu", text);
        assert_eq!(sites.len(), 4);
        assert_eq!(hit(&sites, 0.3, 0.15).unwrap().range, 11..12);
        assert_eq!(&text[sites[1].range.clone()], "あ");
        assert_eq!(normalized_range(text, sites[1].range.clone()), Some(2..5));
        assert_eq!(normalized_range(text, 5..6), None);
        assert_eq!(normalized_range(text, sites[3].range.clone()), Some(8..9));
        assert!(hit(&sites, 0.0, 0.1).is_none());
        assert_eq!(map.for_source("other.yu", "x").len(), 1);
    }
}
