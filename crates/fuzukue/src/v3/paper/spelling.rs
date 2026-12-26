//! Reveal a command supplied by the compositor. Its checked range belongs
//! to the image, while its editable span follows the shared input.
use super::{
    engine::Page,
    ink::{Op, Rect},
    mapping::{Kind, Site},
    reflow::{self, Projection},
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub(super) struct Open {
    pub site: Site,
    pub span: Range<usize>,
}

// A contents list can cover many rows with the same generated origin.
// Never turn it, or a surrounding block of prose, into a text target.
pub(super) fn command(text: &str, site: &Site) -> bool {
    if site.kind != Kind::Embedding {
        return false;
    }
    let Some(raw) = text.get(site.range.clone()) else {
        return false;
    };
    math(text, site)
        || (raw.starts_with(['#', '\\', '['])
            && raw.len() > 1
            && !raw.starts_with("\\contents(")
            && !site.is_drawing(text)
            && !raw.contains(['\r', '\n']))
}

pub(super) fn at(
    page: &Page,
    text: &str,
    selection: Range<usize>,
    current: Option<&Open>,
    landed: bool,
) -> Option<Open> {
    let inside = |r: &Range<usize>| r.start <= selection.start && selection.end <= r.end;
    if let Some(open) = current {
        if let Some(span) = changed(&page.source, open.site.range.clone(), text).filter(inside) {
            // At either edge keep an incomplete expression editable, including
            // deletion of the very first or last delimiter.
            return Some(Open {
                site: open.site.clone(),
                span,
            });
        }
    }
    if !selection.is_empty() {
        return None;
    }
    let head = selection.start;
    let edit = reflow::difference(&page.source, text, head);
    let mut best: Option<Open> = None;
    for site in &page.commands {
        // A failed build may have left another command open earlier in the
        // file. Only use bytes that still belong to this checked origin.
        let mut span = site.range.clone();
        if let Some((old, new)) = &edit {
            if old.end <= span.start {
                span = new.end + (span.start - old.end)..new.end + (span.end - old.end);
            } else if old.start < span.end {
                let Some(updated) = changed(&page.source, span, text) else {
                    continue;
                };
                span = updated;
            }
        }
        if !(span.start < head
            && (head < span.end || (landed && head == span.end && !math(&page.source, site))))
            || best.as_ref().is_some_and(|b| b.span.len() <= span.len())
        {
            continue;
        }
        let raw = &page.source[site.range.clone()];
        if raw.contains('{')
            && !raw.starts_with('#')
            && page.sites.iter().any(|inner| {
                inner.kind == Kind::Literal
                    && site.range.start < inner.range.start
                    && inner.range.end < site.range.end
                    && inner.paragraph == site.paragraph
            })
        {
            continue;
        }
        best = Some(Open {
            site: site.clone(),
            span,
        });
    }
    best
}

pub(super) fn math(text: &str, site: &Site) -> bool {
    if site.kind != Kind::Embedding {
        return false;
    }
    let Some(raw) = text.get(site.range.clone()) else {
        return false;
    };
    let mark = if raw.starts_with("$$") { "$$" } else { "$" };
    raw.len() > 2 * mark.len() && raw.starts_with(mark) && raw.ends_with(mark)
}

pub(super) fn near(text: &str, site: &Site, x: f32) -> usize {
    let raw = &text[site.range.clone()];
    if !math(text, site) {
        return site.range.start + 1;
    }
    let delimiter = if raw.starts_with("$$") { 2 } else { 1 };
    let inner = &raw[delimiter..raw.len() - delimiter];
    let part = ((x - site.left) / (site.right - site.left).max(f32::EPSILON)).clamp(0., 1.);
    let n = (part * inner.graphemes(true).count() as f32).round() as usize;
    site.range.start
        + delimiter
        + inner
            .grapheme_indices(true)
            .nth(n)
            .map_or(inner.len(), |(i, _)| i)
}

// Track edits inside the box by checking both surrounding slices. Never
// project unrelated changes or a different revision into the old formula.
pub(super) fn changed(old: &str, range: Range<usize>, text: &str) -> Option<Range<usize>> {
    let prefix = old.get(..range.start)?;
    let suffix = old.get(range.end..)?;
    let end = text.len().checked_sub(suffix.len())?;
    (end > range.start && text.starts_with(prefix) && text.ends_with(suffix))
        .then_some(range.start..end)
}

// A label is a separate positioned box. Reflowing a whole paragraph
// here would clear other nodes that happen to share the same baseline.
fn in_node(prefix: &str) -> bool {
    let Some((_, tail)) = prefix.rsplit_once(r#"\tex_node(""#) else {
        return false;
    };
    tail.contains(r#""){"#) && !tail.lines().any(|line| line.trim() == "}")
}

pub(super) fn project(
    page: &Page,
    site: &Site,
    text: String,
    span: Range<usize>,
    head: usize,
    widths: &[f32; 128],
) -> Option<Projection> {
    let node = in_node(&page.source[..site.range.start]);
    let isolated = changed(&page.source, site.range.clone(), &text).as_ref() == Some(&span);
    if !node && (!isolated || !page.source[site.range.clone()].starts_with("$$")) {
        // Inline math normally fits in the paragraph. Word wrapping and the
        // following lines then move with it, just like ordinary typing.
        if let Some(p) = reflow::project_measured(
            page,
            text.clone(),
            head,
            Some((site.range.clone(), span.clone())),
            widths,
        ) {
            if p.sites
                .iter()
                .any(|s| s.kind == Kind::Spelling && s.range.end == span.end)
            {
                return Some(p);
            }
        }
    }
    // A numbered display may have several anchors. A floating source block
    // also works when there are overlapping slide panels or no reflow area.
    if !isolated {
        return None;
    }
    let value = text.get(span.clone())?;
    let size = page.area.as_ref().map_or(11., |area| area.em);
    let em = size / page.height_pt;
    let leading = em * 1.22;
    let limit = 0.88;
    let mut rows = vec![(0f32, Vec::new())];
    for (offset, g) in value.grapheme_indices(true) {
        let newline = matches!(g, "\n" | "\r" | "\r\n");
        let width = if newline {
            0.
        } else if g.is_ascii() {
            widths[g.as_bytes()[0] as usize]
        } else {
            1.
        } * size
            / page.width_pt;
        if rows.last()?.0 + width > limit {
            rows.push((0., vec![]))
        }
        let (advance, items) = rows.last_mut()?;
        items.push((offset, g, *advance, width));
        *advance += width;
        if newline {
            rows.push((0., vec![]))
        }
    }
    let total = leading * rows.len() as f32;
    if total > 0.97 {
        return None;
    }
    let width = rows.iter().map(|r| r.0).fold(0., f32::max).min(0.97);
    let x = ((site.left + site.right - width) * 0.5).clamp(0.01, 0.99 - width);
    let mut y = ((site.top + site.bottom - total) * 0.5).clamp(0.01, 0.99 - total);
    if node {
        // Keep the original equation and its connectors visible. Prefer a
        // nearby gap above or below the label for the horizontal spelling.
        for step in 0..4 {
            let offset = (0.25 + step as f32) * leading;
            let gap = [site.top - total - offset, site.bottom + offset]
                .into_iter()
                .find(|&top| {
                    top >= 0.01
                        && top + total <= 0.99
                        && !page.sites.iter().any(|s| {
                            s.range != site.range
                                && s.left < x + width
                                && s.right > x
                                && s.top < top + total
                                && s.bottom > top
                        })
                });
            if let Some(top) = gap {
                y = top;
                break;
            }
        }
    }
    let mut sites = vec![];
    let mut ops = vec![];
    for s in &page.sites {
        if site.range.start <= s.range.start && s.range.end <= site.range.end && !node {
            ops.push(Op::Clear(Rect {
                left: s.left,
                top: s.top,
                right: s.right,
                bottom: s.bottom,
            }));
        } else if s.range.end <= span.start {
            sites.push(s.clone());
        } else if s.range.start >= site.range.end {
            sites.push(Site {
                range: span.end + (s.range.start - site.range.end)
                    ..span.end + (s.range.end - site.range.end),
                ..s.clone()
            });
        }
    }
    ops.push(Op::Clear(Rect {
        left: x - 0.005,
        top: y,
        right: x + width + 0.005,
        bottom: y + total,
    }));
    for (i, (w, line)) in rows.into_iter().enumerate() {
        let mut run = String::new();
        let top = y + leading * i as f32;
        for (offset, g, at, advance) in line {
            let start = span.start + offset;
            sites.push(Site {
                range: start..start + g.len(),
                kind: Kind::Spelling,
                paragraph: site.paragraph,
                row: site.row + i,
                top,
                bottom: top + leading,
                left: x + at,
                right: x + at + advance,
            });
            if advance > 0. {
                run.push_str(g)
            }
        }
        ops.push(Op::Text {
            rect: Rect {
                left: x,
                right: x + w,
                top,
                bottom: top + leading,
            },
            text: run,
            em,
            baseline: None,
        });
    }
    sites.sort_by_key(|s| s.kind != Kind::Spelling);
    Some(Projection {
        source: text,
        sites,
        style_commands: None,
        ops,
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        shift: 0.,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn positioned_math_does_not_reflow_its_neighbours() {
        let node = "\\tex_node(\"pin 200 50 0 -1 24000 0 0 0 0 0 0 -1 10 0\"){\n\n\\tex_inline[";
        assert!(in_node(node));
        assert!(!in_node(&format!("{node}$x$]\n\n}}\n\nText ")));
        assert!(!in_node("Text "));
    }

    #[test]
    fn only_changes_in_the_spelled_range_are_accepted() {
        assert_eq!(changed("前$x$後", 3..6, "前$日本$後"), Some(3..11));
        for other in ["前$x$次", "外$x$後", "前後"] {
            assert_eq!(changed("前$x$後", 3..6, other), None)
        }
    }

    #[test]
    #[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn native_inline_and_numbered_math_open_without_changing_the_document() -> anyhow::Result<()> {
        use super::super::{engine::Canvas, navigation};
        use fuzukue_v3::{layout::Composer, Files};
        let text = format!(
            "\u{feff}{}\r\n式は $x+1$ となる。\r\n\r\n$$:costall\r\nx + 1 = y\r\n$$\r\n",
            include_str!("../document.yu").replace('\n', "\r\n")
        );
        let mut composer = Composer::default();
        let frame = composer.view("paper.yu", &text, &Files::new(), 0, None)?;
        let page = smol::block_on(Canvas::default().draw(
            frame.revision,
            0,
            "paper.yu",
            &text,
            &frame.info,
            frame.frame,
            &Default::default(),
        ))?;
        for token in ["$x+1$", "$$:costall\r\nx + 1 = y\r\n$$"] {
            let site = page
                .sites
                .iter()
                .find(|s| math(&text, s) && &text[s.range.clone()] == token)
                .expect(token);
            let pos = near(&text, site, (site.left + site.right) / 2.);
            let spelling = project(
                &page,
                site,
                text.clone(),
                site.range.clone(),
                pos,
                &[0.57; 128],
            )
            .unwrap();
            assert_eq!(spelling.source, text);
            let raw = spelling
                .sites
                .iter()
                .filter(|s| s.kind == Kind::Spelling)
                .map(|s| &text[s.range.clone()])
                .collect::<String>();
            assert_eq!(raw, token);
            let mut edited = text.clone();
            edited.insert(pos, '8');
            let range = changed(&text, site.range.clone(), &edited).unwrap();
            let p = project(&page, site, edited.clone(), range, pos + 1, &[0.57; 128]).unwrap();
            assert!(p
                .sites
                .iter()
                .any(|s| s.kind == Kind::Spelling && s.range == (pos..pos + 1)));
            assert_eq!(p.source, edited);
            if token.starts_with("$$") {
                let (byte, _) = navigation::destination_with_commands(
                    &page.sites,
                    None,
                    false,
                    0.5,
                    Some(&text),
                )
                .unwrap();
                assert!(site.range.start < byte && byte < site.range.end);
            }
        }
        Ok(())
    }
}
