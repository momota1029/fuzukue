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
        self.with_paragraph_bytes(name, text)
            .map(|(site, _)| site)
            .collect()
    }

    /// Paragraph bytes cover the rendered text, including generated prefixes.
    /// Keep them separate from the editor offsets and from the hit-test sites.
    pub(super) fn with_paragraph_bytes<'a>(
        &'a self,
        name: &'a str,
        text: &'a str,
    ) -> impl Iterator<Item = (Site, &'a Range<usize>)> + 'a {
        let original = original_offset(text);
        self.entries.iter().filter_map(move |e| {
            let p = &e.placement;
            if e.file.as_deref().unwrap_or(&self.file) != name || p.page != self.page {
                return None;
            }
            let range = original(e.source.start)?..original(e.source.end)?;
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

pub(super) fn original_offset(text: &str) -> impl Fn(usize) -> Option<usize> {
    let bom = bom_len(text);
    let math = fuzukue_v3::math::lower(&fuzukue_v3::layout::normalize(text));
    let mut breaks = Vec::new();
    for (i, _) in text[bom..].match_indices("\r\n") {
        breaks.push(i + 1 - breaks.len());
    }
    move |offset: usize| {
        let offset = math.original(offset)?;
        offset.checked_add(bom + breaks.partition_point(|&n| n <= offset))
    }
}

fn bom_len(text: &str) -> usize {
    if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    }
}

pub(super) fn normalized_range(text: &str, range: Range<usize>) -> Option<Range<usize>> {
    let bom = bom_len(text);
    let math = fuzukue_v3::math::lower(&fuzukue_v3::layout::normalize(text));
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
    Some(offset(range.start)?..offset(range.end)?)
}

pub(super) fn hit(sites: &[Site], x: f32, y: f32) -> Option<&Site> {
    sites
        .iter()
        .filter(|s| s.left <= x && x <= s.right && s.top <= y && y <= s.bottom)
        .min_by_key(|s| (s.kind == Kind::Embedding, s.range.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn input_aliases_keep_their_source_positions() {
        // cal is a native math call. Its TeX spelling is shortened while
        // its argument remains addressable, even next to symbol aliases.
        let source = "\u{feff}前\r\n$mathcal(F) * alpha$\r\n次";
        let rendered = "前\n$cal(F) ∗ α$\n次";
        assert_eq!(
            fuzukue_v3::math::lower(&fuzukue_v3::layout::normalize(source)).text,
            rendered
        );
        for (key, mark) in [
            ("mathcal", "cal"),
            ("F", "F"),
            ("*", "∗"),
            ("alpha", "α"),
            ("次", "次"),
        ] {
            let i = source.find(key).unwrap();
            let j = rendered.find(mark).unwrap();
            assert_eq!(
                normalized_range(source, i..i + key.len()),
                Some(j..j + mark.len())
            );
            assert_eq!(original_offset(source)(j), Some(i));
            assert_eq!(original_offset(source)(j + mark.len()), Some(i + key.len()));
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
