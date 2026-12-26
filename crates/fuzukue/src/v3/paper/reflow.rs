//! A temporary page made from the latest editor text and the last good
//! page. Reuse shaped clusters (including inline objects) at their actual
//! advances. Only inserted graphemes need estimated advances. The compositor
//! decides final breaks, column balancing, numbering and pagination.
mod panels;
use super::engine::Page;
use super::ink::{Op, Rect};
use super::mapping::{Kind, Site};
use panels::{Panel, Panels};
use serde::Deserialize;
use std::ops::Range;
use unicode_script::{Script, UnicodeScript as _};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Deserialize)]
pub(super) struct Area {
    // Client-side glyph metrics in points, populated from the display list.
    #[serde(skip)]
    pub(super) glyphs: Vec<(f32, f32, f32)>,
    left: [f32; 2],
    width: f32,
    bottom: f32,
    pub(super) em: f32,
    leading: f32,
    columns_at: Option<usize>,
    gutter: f32,
    wide: Vec<usize>,
    #[serde(default)]
    pub(super) panels: Vec<Panel>,
}

pub(super) struct Projection {
    pub source: String,
    pub sites: Vec<Site>,
    // Only changes to known style delimiters leave every printed
    // character intact and allow another formatting operation immediately.
    pub style_commands: Option<Vec<Site>>,
    pub ops: Vec<Op>,
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub shift: f32,
}

fn rebase(range: &Range<usize>, removed: &Range<usize>, end: usize) -> Option<Range<usize>> {
    // A zero-length origin at the end of a proof follows inserted text.
    if range.start >= removed.end {
        Some(end + (range.start - removed.end)..end + (range.end - removed.end))
    } else if range.end <= removed.start {
        Some(range.clone())
    } else {
        None
    }
}

pub(super) fn project(
    page: &Page,
    source: String,
    head: usize,
    reveal: Option<(Range<usize>, Range<usize>)>,
) -> Option<Projection> {
    project_measured(page, source, head, reveal, &[0.57; 128])
}

// The compositor may consume a whole empty line (including the spaces
// inserted by Enter). Its previous printed neighbour can still locate it.
pub(super) fn blank_start(text: &str, head: usize) -> Option<usize> {
    let (before, after) = text.split_at_checked(head)?;
    let rest = after.trim_start_matches([' ', '\t']);
    if !rest.is_empty() && !rest.starts_with(['\r', '\n']) {
        return None;
    }
    let (previous, pad) = before.rsplit_once('\n')?;
    if crate::indent::prefix(pad) != pad {
        return None;
    }
    let end = previous.trim_end_matches([' ', '\t', '\r', '\n']).len();
    (end > 0).then_some(end)
}

pub(super) fn project_measured(
    page: &Page,
    source: String,
    head: usize,
    reveal: Option<(Range<usize>, Range<usize>)>,
    ascii: &[f32; 128],
) -> Option<Projection> {
    let area = page.area.as_ref()?;
    let old = &*page.source;
    // A caret can expose a box before any text edit. Reuse exactly the
    // replacement path, without a dummy change to the source or undo stack.
    let change = difference(old, &source, head);
    let blank = if reveal.is_none() && !page.features.place {
        let at = change.as_ref().map_or(head, |(old, _)| old.start);
        blank_start(old, at).filter(|_| {
            change
                .as_ref()
                .is_none_or(|(range, _)| old[range.clone()].trim_matches([' ', '\t']).is_empty())
        })
    } else {
        None
    };
    let (mut removed, mut inserted) = match (change, &reveal) {
        (None, None) if blank.is_some() => (head..head, head..head),
        (None, _) => reveal.clone()?,
        (Some(change), None) => change,
        (Some((a, b)), Some((before, after))) => {
            // A still-broken command and the next edit may be in different
            // places. Never shift either end using the other edit's length.
            (
                a.start.min(before.start)..a.end.max(before.end),
                b.start.min(after.start)..b.end.max(after.end),
            )
        }
    };
    if let Some(start) = blank {
        // Replay only whitespace and the new input. Keep all byte offsets
        // in the original manuscript, including CRLF and the base indent.
        removed.start = start;
        inserted.start = start;
    }
    let anchor = page
        .sites
        .iter()
        .filter(|s| s.range.start <= removed.start && s.range.end >= removed.start)
        .min_by_key(|s| {
            (
                s.kind == Kind::Embedding,
                s.range.start != removed.start,
                s.range.len(),
            )
        })?;
    // A figure may be a whole program. Keep its last raster in place while
    // editing the code, even if the next build fails. Only the surrounding
    // text has trustworthy hit targets until the new drawing is typeset.
    if reveal.is_none()
        && removed.start > anchor.range.start
        && removed.end < anchor.range.end
        && anchor.is_drawing(old)
    {
        let end = inserted.end + (anchor.range.end - removed.end);
        let sites = page
            .sites
            .iter()
            .filter_map(|s| {
                let range = rebase(&s.range, &anchor.range, end)?;
                Some(Site { range, ..s.clone() })
            })
            .collect();
        return Some(Projection {
            source,
            sites,
            style_commands: None,
            ops: vec![],
            #[cfg(all(target_os = "linux", feature = "headless-shot"))]
            shift: 0.,
        });
    }
    let paragraph = anchor.paragraph;
    let panels = Panels::on(page, area, paragraph)?;
    let last_paragraph = if removed.is_empty() || blank.is_some() {
        paragraph
    } else {
        page.sites
            .iter()
            .filter(|s| s.range.start < removed.end && removed.end <= s.range.end)
            .min_by_key(|s| (s.kind == Kind::Embedding, s.range.len()))?
            .paragraph
    };
    // While the compositor cannot build, keep a run of edited paragraphs
    // on the same sheet as editable source. Don't cross fixed art or columns.
    if last_paragraph != paragraph
        && (last_paragraph < paragraph
            || area.columns_at.is_some()
            || !area.panels.is_empty()
            || page.features.place)
    {
        return None;
    }
    let paragraphs = paragraph..=last_paragraph;
    let body = area.left[page.index % 2] / page.width_pt;
    let width = area.width / page.width_pt;
    let column = area.columns_at.is_some_and(|i| paragraph >= i) && !area.wide.contains(&paragraph);
    let gutter = area.gutter / page.width_pt;
    let measure = if column {
        (width - gutter) * 0.5
    } else {
        width
    };
    let left = if column && anchor.left >= body + width * 0.5 {
        body + measure + gutter
    } else {
        body
    };
    let right = left + measure;
    let leading = area.leading / page.height_pt;
    let bottom = (area.bottom / page.height_pt).min(1.);
    if !(leading > 0. && measure > 0. && area.em > 0.) {
        return None;
    }

    // The first origin at a cluster is the innermost one. Never redraw
    // enclosing command sites on top of their own argument's literal.
    let in_column = |s: &Site| {
        let x = (s.left + s.right) * 0.5;
        x >= left - 0.001 && x <= right + 0.001
    };
    let mut original: Vec<_> = page
        .sites
        .iter()
        .filter(|s| paragraphs.contains(&s.paragraph) && in_column(s))
        .collect();
    original.dedup_by(|a, b| {
        if a.paragraph != b.paragraph || a.row != b.row || a.left != b.left || a.right != b.right {
            return false;
        }
        // A glyph can belong to both a slide command and a nested literal.
        let rank = |s: &Site| (s.kind == Kind::Embedding, s.range.len());
        if rank(a) < rank(b) {
            *b = *a;
        }
        true
    });
    let first = *original.first()?;
    let last = *original.last()?;
    let top = first.top;
    let stop = last.bottom;
    let covers = |at| {
        reveal
            .as_ref()
            .is_some_and(|(r, _)| r.start <= at && at <= r.end)
    };
    // A blank between the header and its first sentence is still inside
    // the compositor's first paragraph. Keep the sentence on its own row.
    let before_body = blank.is_some()
        && last.range.end > removed.end
        && anchor.range.end == removed.start
        && anchor.kind == Kind::Embedding
        && crate::indent::opens(&old[anchor.range.clone()]);
    if stop > bottom + 0.003
        || (first.range.start > removed.start && !covers(removed.start))
        || (blank.is_some() && !before_body && last.range.end != removed.start)
        || (blank.is_none() && last.range.end < removed.end && !covers(removed.end))
    {
        return None;
    }
    // Do not crop a ligature at an interior byte boundary.
    for s in &original {
        if s.range.start < removed.start && removed.start < s.range.end {
            inserted.start = s.range.start;
            removed.start = s.range.start;
        }
        if s.range.start < removed.end && removed.end < s.range.end {
            inserted.end = inserted.end.checked_add(s.range.end - removed.end)?;
            removed.end = s.range.end;
        }
    }
    let added = source.get(inserted.clone())?;
    // With an unfinished expression in one paragraph, typing in another
    // should not reveal every intervening heading and command. Reuse the
    // strip only if the complete gap between both origins is unchanged.
    let middle = (|| {
        if last_paragraph == paragraph {
            return None;
        }
        let before = *original.iter().rfind(|s| s.paragraph == paragraph)?;
        let after = *original.iter().find(|s| s.paragraph == last_paragraph)?;
        let gap = old.get(before.range.end..after.range.start)?;
        let start = inserted.start + added.find(['\r', '\n'])?;
        let end = start + gap.len();
        if !gap.starts_with(['\r', '\n'])
            || end > inserted.end
            || source.get(start..end)? != gap
            || after.top < before.bottom
            || reveal
                .as_ref()
                .is_some_and(|(_, span)| span.start < end && start < span.end)
        {
            return None;
        }
        Some((before, after, start..end))
    })();
    let rebase = |range: &Range<usize>| rebase(range, &removed, inserted.end);
    // A source site covers the whole row (including tall objects). Use the
    // actual type size and baseline at the insertion point for provisional
    // text. An older host without the display list still has the body em.
    let glyph = (anchor.kind != Kind::Embedding)
        .then(|| {
            let left = anchor.left * page.width_pt;
            let top = anchor.top * page.height_pt;
            area.glyphs.iter().copied().find_map(|(x, y, em)| {
                ((x - left).abs() < 0.05
                    && y >= top
                    && y <= anchor.bottom * page.height_pt
                    && em > 0.
                    && em <= page.height_pt)
                    .then_some((em, (y - top) / page.height_pt))
            })
        })
        .flatten();
    let size = glyph.map_or(area.em, |(em, _)| em);
    let text_em = size / page.height_pt;
    let mut row = Row {
        source: &source,
        quarter: 0.25 * size / page.width_pt,
        panels: &panels,
        bottom,
        x: first.left,
        y: top,
        left,
        right,
        leading,
        em: text_em,
        line_box: glyph.map(|(_, baseline)| (anchor.bottom - anchor.top, baseline)),
        index: first.row,
        paragraph,
        ops: vec![],
        sites: vec![],
    };
    // Yumark includes a same-line quarter space in the *left* cluster's
    // advance. Lift it out of a copied cluster before deciding the new
    // neighbours and line breaks. Never copy this padding into a glyph.
    let has_pad = |i: usize, s: &Site| {
        original
            .get(i + 1)
            .is_some_and(|next| s.row == next.row && needs_quarter(old, s, next.kind, &next.range))
    };
    let clusters = original.iter().copied().enumerate();
    // If the writer starts a sibling at the very end of an indented
    // block, its closing marks stay with the preceding paragraph.
    let leaves_body = removed.is_empty()
        && last.range == removed
        && added.starts_with(['\r', '\n'])
        && added
            .lines()
            .find(|s| crate::indent::prefix(s) != *s)
            .is_some_and(|line| {
                crate::indent::prefix(line).len()
                    < crate::indent::body_prefix(old, removed.start).len()
            });
    for (i, s) in clusters.clone().filter(|(_, s)| {
        s.range.end <= removed.start && (s.range.start < removed.end || leaves_body)
    }) {
        row.copy(s, s.range.clone(), has_pad(i, s))?;
    }
    let mut hidden_until = if blank.is_some() {
        inserted.start + crate::indent::prefix(added).len()
    } else {
        0
    };
    let mut unprinted_header = before_body && anchor.left == anchor.right;
    for (i, g) in added.grapheme_indices(true) {
        if row.y >= bottom {
            break;
        }
        let start = inserted.start + i;
        if start < hidden_until {
            continue;
        }
        if let Some((before, after, gap)) = &middle {
            if start == gap.start {
                let dy = row.y - before.top;
                row.ops.push(Op::Copy {
                    from: Rect {
                        left,
                        right,
                        top: before.bottom,
                        bottom: after.top,
                    },
                    left,
                    top: before.bottom + dy,
                });
                for s in page.sites.iter().filter(|s| {
                    paragraph < s.paragraph
                        && s.paragraph < last_paragraph
                        && in_column(s)
                        && before.range.end <= s.range.start
                        && s.range.end <= after.range.start
                }) {
                    row.sites.push(Site {
                        range: gap.start + (s.range.start - before.range.end)
                            ..gap.start + (s.range.end - before.range.end),
                        top: s.top + dy,
                        bottom: s.bottom + dy,
                        ..s.clone()
                    });
                }
                row.x = after.left;
                row.y = after.top + dy;
                row.index = after.row;
                row.paragraph = after.paragraph;
            }
            if gap.contains(&start) {
                continue;
            }
        }
        let kind = if reveal
            .as_ref()
            .is_some_and(|(_, span)| span.contains(&start))
        {
            Kind::Spelling
        } else {
            Kind::Literal
        };
        if matches!(g, "\n" | "\r" | "\r\n") {
            // The two neighbouring glyphs already carry both edges of a
            // normal line break. Only an empty line needs a caret stop.
            if row.sites.last().is_none_or(|s| s.row != row.index) {
                row.place(0., row.em, start..start, kind)?;
            }
            if unprinted_header {
                unprinted_header = false;
            } else {
                row.next();
            }
            let mut end = start + g.len();
            // Don't paint the structural columns created by Enter. Extra
            // spaces typed after the base indentation are ordinary prose.
            if kind == Kind::Literal && source[end..inserted.end].starts_with([' ', '\t']) {
                let base = crate::indent::body_prefix(&source, end);
                end = (end + base.len()).min(inserted.end);
                hidden_until = end;
            }
            if end == inserted.end && (last.range.end <= removed.end || before_body) {
                row.place(0., row.em, end..end, kind)?;
            }
        } else {
            let advance = if g.is_ascii() {
                ascii[g.as_bytes()[0] as usize]
            } else {
                1.
            };
            row.text(
                g,
                start..start + g.len(),
                kind,
                advance * size / page.width_pt,
            )?;
        }
    }
    // A generated label and the first sentence usually share a baseline.
    // While the header is exposed, show its actual line break so it cannot
    // be mistaken for a same-line argument such as "\title: Name".
    if before_body
        || reveal.as_ref().is_some_and(|(before, after)| {
            before == &removed
                && after == &inserted
                && crate::indent::opens(&old[before.clone()])
                && old[before.end..]
                    .trim_start_matches([' ', '\t'])
                    .starts_with(['\r', '\n'])
                && original
                    .iter()
                    .any(|s| s.range.start > before.end && !s.range.is_empty())
        })
    {
        row.next();
        row.x = first.left + size / page.width_pt;
    }
    for (i, s) in clusters
        .filter(|(_, s)| s.range.start >= removed.end && !(leaves_body && s.range == removed))
    {
        if row.y >= bottom {
            break;
        }
        row.copy(s, rebase(&s.range)?, has_pad(i, s))?;
    }
    let mut shift = if panels.is_empty() && paragraph == last_paragraph {
        (row.index as f32 - last.row as f32) * leading
    } else {
        // A full-width obstacle can advance a line by a non-integral step.
        row.y - last.top
    };
    if blank.is_some() && shift > 0. && panels.is_empty() {
        // Reuse any empty rows already present in the checked image.
        if let Some(next) = page
            .sites
            .iter()
            .filter(|s| s.top >= stop && in_column(s))
            .map(|s| s.top)
            .min_by(f32::total_cmp)
        {
            let rows = ((next - last.top) / leading - 1.).round().max(0.);
            shift = (shift - rows * leading).max(0.);
        }
    }
    // A single translated texture carries every later line and illustration
    // in this column. Keep the margin, header and folio fixed. At a full-width
    // panel both columns move together; never cut the panel down its middle.
    let split = if column {
        page.sites
            .iter()
            .filter(|s| s.top > stop && area.wide.contains(&s.paragraph))
            .map(|s| s.top)
            .fold(bottom, f32::min)
    } else {
        bottom
    };
    let mut ops = vec![Op::Clear(Rect {
        left,
        top,
        right,
        bottom: split,
    })];
    if split < bottom {
        ops.push(Op::Clear(Rect {
            left: body,
            top: split,
            right: body + width,
            bottom,
        }));
    }
    let mut move_below = |left, right, from: f32, to: f32| {
        let end = to.min(bottom - shift);
        if end > from {
            ops.push(Op::Copy {
                from: Rect {
                    left,
                    right,
                    top: from,
                    bottom: end,
                },
                left,
                top: from + shift,
            });
        }
    };
    move_below(left, right, stop, split);
    if split < bottom {
        move_below(body, body + width, split, bottom);
    }
    panels.protect(&mut ops);
    ops.append(&mut row.ops);
    for s in &page.sites {
        if paragraphs.contains(&s.paragraph) && in_column(s) {
            continue;
        }
        let Some(range) = rebase(&s.range) else {
            continue;
        };
        let fixed = panels.owns(s.paragraph);
        let dy = if !fixed && s.top >= stop && (in_column(s) || s.top >= split) {
            shift
        } else {
            0.
        };
        if !fixed && s.top + dy >= bottom {
            continue;
        }
        if dy != 0.
            && panels.intersects(Rect {
                left: s.left,
                right: s.right,
                top: s.top + dy,
                bottom: s.bottom + dy,
            })
        {
            // A later paragraph would need a second independent rebreak.
            return None;
        }
        row.sites.push(Site {
            range,
            top: s.top + dy,
            bottom: s.bottom + dy,
            ..s.clone()
        });
    }
    Some(Projection {
        sites: row.sites,
        source,
        style_commands: None,
        ops,
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        shift,
    })
}

// Anchor repeated runs to the current caret. Prefix and suffix must never
// overlap even when undo replaces a selection with a shorter string.
pub(crate) fn difference(a: &str, b: &str, head: usize) -> Option<(Range<usize>, Range<usize>)> {
    if a == b {
        return None;
    }
    // The changed paragraph can be megabytes away from either end. Skip
    // equal blocks with slice comparisons and scan at most one block by byte.
    const BLOCK: usize = 2048;
    let prefix = a
        .as_bytes()
        .chunks_exact(BLOCK)
        .zip(b.as_bytes().chunks_exact(BLOCK))
        .take_while(|(x, y)| x == y)
        .count()
        * BLOCK;
    let mut start = prefix
        + a.as_bytes()[prefix..]
            .iter()
            .zip(&b.as_bytes()[prefix..])
            .take_while(|(x, y)| x == y)
            .count();
    // In a run of identical graphemes, the common prefix can extend past
    // the caret. An insertion ends at the caret, a deletion starts there.
    if let Some(at) = head.checked_sub(b.len().saturating_sub(a.len())) {
        if at < start
            && a.is_char_boundary(at)
            && b.is_char_boundary(head)
            && a[at..].ends_with(&b[head..])
        {
            start = at;
        }
    }
    while !a.is_char_boundary(start) || !b.is_char_boundary(start) {
        start -= 1;
    }
    let left = &a.as_bytes()[start..];
    let right = &b.as_bytes()[start..];
    let tail = left
        .rchunks_exact(BLOCK)
        .zip(right.rchunks_exact(BLOCK))
        .take_while(|(x, y)| x == y)
        .count()
        * BLOCK;
    let mut suffix = tail
        + left[..left.len() - tail]
            .iter()
            .rev()
            .zip(right[..right.len() - tail].iter().rev())
            .take_while(|(x, y)| x == y)
            .count();
    while !a.is_char_boundary(a.len() - suffix) || !b.is_char_boundary(b.len() - suffix) {
        suffix -= 1;
    }
    Some((start..a.len() - suffix, start..b.len() - suffix))
}

#[test]
fn compare_long_unicode_text_and_repeated_edits() {
    let before = "あ".repeat(1750);
    let after = "🙂".repeat(2003);
    let at = before.len();
    for (old, new) in [("一", "丁"), ("", "🙂"), ("令和", ""), ("", "改行\n")] {
        let a = format!("{before}{old}{after}");
        let b = format!("{before}{new}{after}");
        assert_eq!(
            difference(&a, &b, at + new.len()),
            Some((at..at + old.len(), at..at + new.len()))
        );
    }
    assert_eq!(difference("あああ", "ああ", 3), Some((3..6, 3..3)));
    assert_eq!(difference("ああ", "あああ", 6), Some((3..3, 3..6)));
}

// Match Yumark's spacing::classify at literal cluster boundaries. Commands
// may render something unrelated to their source, so leave their metrics alone.
fn needs_quarter(source: &str, left: &Site, kind: Kind, right: &Range<usize>) -> bool {
    if left.range.end != right.start || left.kind == Kind::Embedding || kind == Kind::Embedding {
        return false;
    }
    let first = |range: &Range<usize>| source.get(range.clone())?.chars().next();
    let (Some(a), Some(b)) = (first(&left.range), first(right)) else {
        return false;
    };
    let japanese = |c: char| {
        matches!(
            c.script(),
            Script::Han | Script::Hiragana | Script::Katakana
        ) || matches!(c, '々' | '〆' | '〇' | 'ー')
    };
    let western = |c: char| {
        c.is_ascii_digit()
            || (c.script() == Script::Latin
                && c.is_alphabetic()
                && !matches!(c, 'Ａ'..='Ｚ' | 'ａ'..='ｚ'))
    };
    (japanese(a) && western(b)) || (western(a) && japanese(b))
}

struct Row<'a> {
    source: &'a str,
    quarter: f32,
    panels: &'a Panels,
    bottom: f32,
    x: f32,
    y: f32,
    left: f32,
    right: f32,
    leading: f32,
    em: f32,
    line_box: Option<(f32, f32)>,
    index: usize,
    paragraph: usize,
    ops: Vec<Op>,
    sites: Vec<Site>,
}

impl Row<'_> {
    fn next(&mut self) {
        self.index += 1;
        self.y += self.leading;
        self.x = self.left;
    }
    fn place(&mut self, width: f32, height: f32, range: Range<usize>, kind: Kind) -> Option<Rect> {
        let row = self.index;
        let gap =
            if self.sites.last().is_some_and(|prev| {
                prev.row == row && needs_quarter(self.source, prev, kind, &range)
            }) {
                self.quarter
            } else {
                0.
            };
        if self.panels.is_empty() {
            if self.x > self.left && self.x + gap + width > self.right + 0.0001 {
                self.next();
            }
        } else {
            loop {
                if self.y + height > self.bottom + f32::EPSILON {
                    return None;
                }
                let (left, right, below) = self.panels.band(Rect {
                    left: self.left,
                    right: self.right,
                    top: self.y,
                    bottom: self.y + height.max(self.em),
                });
                let start = self.x.max(left);
                let pad = if row == self.index { gap } else { 0. };
                if start + pad + width <= right + f32::EPSILON {
                    self.x = start;
                    break;
                }
                if self.x > self.left {
                    self.next();
                } else {
                    self.y = below?;
                    self.index += 1;
                }
            }
        }
        if self.index == row && gap > 0. {
            self.x += gap;
            self.sites.last_mut()?.right = self.x;
        }
        let rect = Rect {
            left: self.x,
            right: self.x + width,
            top: self.y,
            bottom: self.y + height,
        };
        self.sites.push(Site {
            range,
            kind,
            paragraph: self.paragraph,
            row: self.index,
            left: rect.left,
            right: rect.right,
            top: rect.top,
            bottom: rect.bottom,
        });
        self.x += width;
        Some(rect)
    }
    fn copy(&mut self, s: &Site, range: Range<usize>, has_pad: bool) -> Option<()> {
        if s.kind == Kind::Embedding && s.range.is_empty() {
            // Keep the compositor's alignment for generated end marks.
            self.x = self.x.max(s.left);
        }
        let right = if has_pad && s.right - s.left > self.quarter {
            s.right - self.quarter
        } else {
            s.right
        };
        let to = self.place((right - s.left).max(0.), s.bottom - s.top, range, s.kind)?;
        if right <= s.left {
            return Some(());
        }
        if let Some(Op::Copy { from, left, top }) = self.ops.last_mut() {
            if *top == to.top
                && from.top == s.top
                && from.bottom == s.bottom
                && from.right == s.left
                && (*left + from.right - from.left - to.left).abs() < 0.00001
            {
                from.right = right;
                return Some(());
            }
        }
        self.ops.push(Op::Copy {
            from: Rect {
                left: s.left,
                right,
                top: s.top,
                bottom: s.bottom,
            },
            left: to.left,
            top: to.top,
        });
        Some(())
    }
    fn text(&mut self, g: &str, range: Range<usize>, kind: Kind, advance: f32) -> Option<()> {
        let next = self.place(
            advance,
            self.line_box.map_or(self.em, |(height, _)| height),
            range,
            kind,
        )?;
        if let Some(Op::Text { rect, text, .. }) = self.ops.last_mut() {
            if rect.top == next.top && rect.right == next.left {
                rect.right = next.right;
                text.push_str(g);
                return Some(());
            }
        }
        self.ops.push(Op::Text {
            rect: next,
            text: g.to_owned(),
            em: self.em,
            baseline: self.line_box.map(|(_, baseline)| baseline),
        });
        Some(())
    }
}

#[cfg(test)]
mod tests;
