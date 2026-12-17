//! Paragraph boundaries are the hard breaks that reset Flow, not soft wraps.
//! Compare the resolved projection, including generated labels and expanded
//! math, so a definition or forward reference can invalidate distant rows.
use super::*;
use std::ops::Range;

#[derive(Default)]
struct Paragraph {
    base: usize,
    parts: Vec<Part>,
    rows: Range<usize>,
}

pub(super) struct Plan(Vec<Paragraph>);

impl Plan {
    pub(super) fn new(parts: &[Part]) -> Option<Self> {
        let mut paragraphs = Vec::new();
        let mut current = Paragraph {
            base: parts.first().map_or(0, |p| p.span.start),
            ..Default::default()
        };
        let mut lists = 0usize;
        let mut table = false;
        for part in parts {
            // Gutter widths and column widths depend on all siblings. Never
            // cut through these blocks. A clipped or composing projection can
            // lose a marker, in which case let the ordinary flow handle it.
            match part.block {
                Block::ListStart => lists += 1,
                Block::ListEnd => lists = lists.checked_sub(1)?,
                Block::Item if lists == 0 => return None,
                Block::Cell { first, .. } => {
                    if !table && !first {
                        return None;
                    }
                    table = true;
                }
                Block::TableEnd { .. } if !table => return None,
                Block::TableEnd { .. } => table = false,
                _ => {}
            }

            if lists == 0
                && !table
                && part.block == Block::Inline
                && let PartKind::Text(style) = part.kind
                && !part.text.is_empty()
            {
                if part.span.end.checked_sub(part.span.start)? != part.text.len() {
                    return None;
                }
                let mut at = part.span.start;
                let mut rest = part.text.as_str();
                loop {
                    let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
                    if end != 0 {
                        let start = at.checked_sub(current.base)?;
                        current.parts.push(Part {
                            span: SourceRange::new(start, start + end),
                            text: rest[..end].into(),
                            kind: PartKind::Text(style),
                            block: Block::Inline,
                        });
                    }
                    if end == rest.len() {
                        break;
                    }
                    let next = end
                        + if rest[end..].starts_with("\r\n") {
                            2
                        } else {
                            1
                        };
                    at += next;
                    rest = &rest[next..];
                    paragraphs.push(current);
                    current = Paragraph {
                        base: at,
                        ..Default::default()
                    };
                }
            } else {
                let local = |span: SourceRange| {
                    Some(SourceRange::new(
                        span.start.checked_sub(current.base)?,
                        span.end.checked_sub(current.base)?,
                    ))
                };
                let mut part = part.clone();
                part.span = local(part.span)?;
                if let PartKind::Math { spans, .. } = &mut part.kind {
                    spans.whole = local(spans.whole)?;
                    spans.body = local(spans.body)?;
                }
                current.parts.push(part);
            }
        }
        paragraphs.push(current);
        (lists == 0 && !table).then_some(Self(paragraphs))
    }

    pub(super) fn layout(
        &mut self,
        previous: Option<&Measurement>,
        width: Pixels,
        wrap: bool,
        theme: Theme,
        typesetter: &mut Typesetter<'_>,
    ) -> DocumentLayout {
        let (old, old_rows) = previous
            .and_then(|m| Some((m.plan.as_ref()?.0.as_slice(), m.layout.rows.as_slice())))
            .unwrap_or_default();
        let new = &mut self.0;
        let prefix = old
            .iter()
            .zip(new.iter())
            .take_while(|(a, b)| a.parts == b.parts)
            .count();
        let suffix = old[prefix..]
            .iter()
            .rev()
            .zip(new[prefix..].iter().rev())
            .take_while(|(a, b)| a.parts == b.parts)
            .count();
        let end = new.len() - suffix;
        #[cfg(any(test, feature = "math-audit"))]
        crate::profile::record(|s| {
            if prefix + suffix == 0 {
                s.builds += 1;
            } else {
                s.incremental += 1;
            }
            s.rebuilt += end - prefix;
            s.retained_prefix += prefix;
            s.retained_suffix += suffix;
        });

        let mut rows = Vec::with_capacity(old_rows.len().max(new.len()));
        for (i, paragraph) in new.iter_mut().enumerate() {
            let start = rows.len();
            if (prefix..end).contains(&i) {
                rows.extend(DocumentLayout::wrap_rows(
                    &paragraph.parts,
                    0,
                    width,
                    wrap,
                    theme,
                    typesetter,
                    true,
                ));
            } else {
                let j = if i < prefix {
                    i
                } else {
                    old.len() - suffix + (i - end)
                };
                rows.extend_from_slice(&old_rows[old[j].rows.clone()]);
            }
            for row in &mut rows[start..] {
                row.base = paragraph.base;
            }
            paragraph.rows = start..rows.len();
        }
        // Alignment groups may straddle a hard break. Repeat only placement
        // and source ordering, summing heights in the original f32 order.
        DocumentLayout::place(rows, width, theme, true)
    }
}
