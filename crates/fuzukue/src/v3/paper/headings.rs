//! The standard article heading is a plain title preceded by the automatic
//! section number and an ideographic space. Older hosts map every cluster
//! to the entire heading. Recover the title only from a complete run whose
//! paragraph byte ranges, separator glyph and source boundaries agree.
use super::{
    canvas::Canvas,
    mapping::{Kind, Offsets, Site},
};
use crate::indent;
use std::ops::Range;

pub(super) fn sites(
    canvas: &Canvas,
    name: &str,
    source: &str,
    offsets: &Offsets,
    width: f32,
    height: f32,
) -> (Vec<Site>, Vec<Site>) {
    let mut result = Vec::new();
    // Keep the complete authored range once, before splitting the number
    // and title into separate hit targets. A display may have many glyphs.
    let mut commands = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut spans = Vec::new();
    let mapped = canvas.map().with_paragraph_bytes(name, source, offsets);
    let mut origins = super::blocks::origins(mapped, source).peekable();
    while let Some((site, bytes)) = origins.next() {
        if site.range.is_empty()
            && origins.peek().is_some_and(|(next, _)| {
                next.range == site.range && next.row == site.row && next.left == site.right
            })
            && !canvas.has_glyph(
                site.left * width,
                site.right * width,
                site.top * height,
                site.bottom * height,
            )
        {
            continue;
        }
        if site.kind == Kind::Embedding
            && seen.insert(site.range.clone())
            && super::spelling::command(source, &site)
        {
            commands.push(site.clone());
        }
        if site.kind != Kind::Embedding || !source[site.range.clone()].starts_with('#') {
            result.push(site);
            continue;
        }
        let first = result.len();
        let paragraph = site.paragraph;
        let range = site.range.clone();
        result.push(site);
        spans.clear();
        spans.push(bytes);
        while let Some((next, bytes)) = origins.next_if(|(s, _)| {
            s.paragraph == paragraph && s.kind == Kind::Embedding && s.range == range
        }) {
            result.push(next);
            spans.push(bytes);
        }
        recover(&mut result[first..], &spans, source, |s| {
            canvas.blank_em(
                s.left * width,
                s.top * height,
                s.bottom * height,
                (s.right - s.left) * width,
            )
        });
    }
    (result, commands)
}

fn recover(
    sites: &mut [Site],
    spans: &[&Range<usize>],
    source: &str,
    blank: impl FnOnce(&Site) -> bool,
) -> Option<()> {
    let range = sites.first()?.range.clone();
    let line = source.get(range.clone())?;
    let rest = line.trim_start_matches('#');
    let level = line.len() - rest.len();
    let marker = rest.find([' ', '\t'])?;
    if level == 0
        || line.contains(['\n', '\r'])
        || (marker != 0 && (!rest.starts_with(':') || marker == 1))
    {
        return None;
    }
    let content = rest[marker..].trim_start_matches([' ', '\t']);
    let title = content.trim_end_matches([' ', '\t']);
    let start = range.end - content.len();
    let rendered = spans.last()?.end.checked_sub(title.len())?;
    let gap = rendered.checked_sub('　'.len_utf8())?;
    let i = spans.iter().position(|span| span.start == gap)?;
    if title.is_empty()
        || i < 2 * level - 1
        || (spans[0].start != 0 && indent::body_prefix(source, range.start).is_empty())
        || spans.windows(2).any(|p| p[0].end != p[1].start)
        || spans[..i].iter().any(|s| s.len() != 1)
        || spans[i].end != rendered
        || !blank(&sites[i])
        || spans[i + 1..]
            .iter()
            .any(|s| s.is_empty() || !title.is_char_boundary(s.start - rendered))
    {
        return None;
    }
    // Include the generated number when projecting an edit, but never map it
    // to a literal or let it swallow the first typed character.
    for s in &mut sites[..=i] {
        s.range.end = start;
    }
    for (site, span) in sites[i + 1..].iter_mut().zip(&spans[i + 1..]) {
        site.kind = Kind::Literal;
        site.range = start + (span.start - rendered)..start + (span.end - rendered);
    }
    Some(())
}

/// The automatic number itself is not editable. Land on the adjacent
/// title instead of selecting the heading's markup in the source editor.
pub(super) fn title_start<'a>(site: &Site, sites: &'a [Site], source: &str) -> Option<&'a Site> {
    if site.kind != Kind::Embedding || !source.get(site.range.clone())?.starts_with('#') {
        return None;
    }
    sites.iter().find(|s| {
        s.paragraph == site.paragraph && s.kind == Kind::Literal && s.range.start == site.range.end
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn leave_nonstandard_or_partial_headings_as_embeddings() {
        let source = "#:one 題a";
        let site = Site {
            range: 0..source.len(),
            kind: Kind::Embedding,
            paragraph: 1,
            row: 0,
            left: 0.,
            right: 0.25,
            top: 0.,
            bottom: 1.,
        };
        let mut sites = vec![site; 4];
        let valid = [&(0..1), &(1..4), &(4..7), &(7..8)];
        assert!(recover(&mut sites, &valid, source, |_| false).is_none());
        let different = [&(0..1), &(1..4), &(4..5), &(5..8)];
        assert!(recover(&mut sites, &different, source, |_| true).is_none());
        assert!(recover(&mut sites[..3], &valid[..3], source, |_| true).is_none());
        assert!(sites.iter().all(|s| s.kind == Kind::Embedding));
        recover(&mut sites, &valid, source, |_| true).unwrap();
        assert_eq!(&source[sites[2].range.clone()], "題");
        assert_eq!(&source[sites[3].range.clone()], "a");
        assert!(title_start(&sites[0], &sites, r"\foo()題a").is_none());
    }

    #[test]
    #[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn real_heading_title_caret_and_insertion_keep_the_number_and_anchor() -> anyhow::Result<()> {
        use super::super::{engine, mapping::hit, reflow, spelling};
        use fuzukue_v3::{layout::Composer, Files};
        let source = format!(
            "\u{feff}{}\r\n## Sub見出し\r\n",
            include_str!("../document.yu")
                .replace("# はじめに", "#:one はじめに")
                .replace('\n', "\r\n")
        );
        let frame = Composer::default().view("article.yu", &source, &Files::new(), 0, None)?;
        let page = smol::block_on(engine::Canvas::default().draw(
            frame.revision,
            0,
            "article.yu",
            &source,
            &frame.info,
            frame.frame,
            &Default::default(),
        ))?;
        for title in ["はじめに", "Sub見出し"] {
            let start = source.find(title).unwrap();
            let open = spelling::at(&page, &source, start..start, None, false).unwrap();
            let line = source.lines().find(|line| line.ends_with(title)).unwrap();
            assert_eq!(&source[open.span.clone()], line);
            let exposed = spelling::project(
                &page,
                &open.site,
                source.clone(),
                open.span,
                start,
                &[0.57; 128],
            )
            .unwrap();
            let shown = exposed
                .sites
                .iter()
                .filter(|s| s.kind == Kind::Spelling)
                .map(|s| &source[s.range.clone()])
                .collect::<String>();
            assert_eq!(shown, line);
            assert!(exposed.sites.iter().any(|s| s.range.start == start));
            let prefix = page
                .sites
                .iter()
                .find(|s| s.kind == Kind::Embedding && s.range.end == start)
                .unwrap();
            assert_eq!(
                title_start(prefix, &page.sites, &source)
                    .unwrap()
                    .range
                    .start,
                start
            );
            for (byte, ch) in title.char_indices() {
                let at = start + byte;
                let site = page
                    .sites
                    .iter()
                    .find(|s| s.kind == Kind::Literal && s.range.start == at)
                    .unwrap();
                let clicked = hit(
                    &page.sites,
                    (site.left + site.right) * 0.5,
                    (site.top + site.bottom) * 0.5,
                )
                .unwrap();
                assert_eq!(clicked.range, at..at + ch.len_utf8());
                let mut edited = source.clone();
                edited.insert(at, '追');
                let inserted = at..at + "追".len();
                let projection = reflow::project(&page, edited, inserted.end, None).unwrap();
                assert!(projection
                    .sites
                    .iter()
                    .any(|s| s.kind == Kind::Literal && s.range == inserted));
                assert!(projection
                    .sites
                    .iter()
                    .any(|s| s.kind == Kind::Embedding && s.range == prefix.range));
            }
        }
        Ok(())
    }
}
