//! Expand a paper hit in the source. A glyph can be a ligature, half of a
//! grapheme, or have an enclosing command mapped to the same rectangle.
use super::{Kind, Range, Site};
use unicode_script::{Script, UnicodeScript as _};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Unit {
    Word,
    Paragraph,
}

fn japanese(c: char) -> Option<Script> {
    match c {
        '\u{30fc}' | '\u{ff70}' => Some(Script::Katakana),
        _ => match c.script() {
            script @ (Script::Han | Script::Hiragana | Script::Katakana) => Some(script),
            _ => None,
        },
    }
}

// Unicode word boundaries split adjacent Han characters and hiragana.
// Keep a run of the same script together. Elsewhere use the usual word
// boundaries, including apostrophes, decimals and combined emoji.
fn word(text: &str, offset: usize) -> Option<Range<usize>> {
    let (i, cluster) = text
        .grapheme_indices(true)
        .find(|(i, g)| offset < i + g.len())?;
    if let Some(script) = japanese(cluster.chars().next()?) {
        let same = |s: &str| s.chars().next().and_then(japanese) == Some(script);
        let mut result = i..i + cluster.len();
        for g in text[..i].graphemes(true).rev().take_while(|s| same(s)) {
            result.start -= g.len();
        }
        for g in text[result.end..].graphemes(true).take_while(|s| same(s)) {
            result.end += g.len();
        }
        return Some(result);
    }
    let (start, token) = text
        .split_word_bound_indices()
        .find(|(start, s)| offset < start + s.len())?;
    Some(start.min(i)..(start + token.len()).max(i + cluster.len()))
}

impl Unit {
    pub(super) fn range(self, text: &str, sites: &[Site], hit: &Site) -> Option<Range<usize>> {
        if hit.kind == Kind::Embedding || hit.range.is_empty() {
            return None;
        }
        // At a break the same paragraph may span rows. Never bridge a
        // missing origin, the start of a new block or a different page.
        let mut pieces = sites
            .iter()
            .filter(|s| s.paragraph == hit.paragraph && !s.range.is_empty())
            .filter(|s| {
                s.kind == hit.kind
                    || (self == Self::Paragraph
                        && hit.kind == Kind::Literal
                        && s.kind == Kind::Embedding
                        && text
                            .get(s.range.clone())
                            .is_some_and(super::format::inline_call))
            })
            .map(|s| s.range.clone())
            .collect::<Vec<_>>();
        pieces.sort_unstable_by_key(|s| s.start);
        let mut span = pieces.first()?.clone();
        for next in &pieces[1..] {
            if next.start <= span.end
                || (self == Self::Paragraph
                    && text
                        .get(span.end..next.start)
                        .is_some_and(|gap| gap.trim().is_empty() && gap.matches('\n').count() <= 1))
            {
                span.end = span.end.max(next.end);
            } else if next.start > hit.range.start {
                break;
            } else {
                span = next.clone();
            }
        }
        if !span.contains(&hit.range.start) {
            return None;
        }
        if self == Self::Paragraph {
            return Some(span);
        }
        let part = word(text.get(span.clone())?, hit.range.start - span.start)?;
        Some(span.start + part.start..span.start + part.end)
    }
}

pub(super) fn extend(origin: &Range<usize>, target: Range<usize>) -> (Range<usize>, bool) {
    (
        origin.start.min(target.start)..origin.end.max(target.end),
        target.start < origin.start,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn japanese_runs_and_unicode_words() {
        for (text, on, expected) in [
            ("原稿をカーテンで隠す", "稿", "原稿"),
            ("原稿をカーテンで隠す", "テ", "カーテン"),
            ("原稿を書いた。", "い", "いた"),
            ("机と時々の記録", "々", "時々"),
            ("数値3.14を", ".", "3.14"),
            ("can't edit", "'", "can't"),
            ("cafe\u{301}!", "\u{301}", "cafe\u{301}"),
            ("A👩‍💻B", "💻", "👩‍💻"),
            ("紙。次", "。", "。"),
        ] {
            let r = word(text, text.find(on).unwrap()).unwrap();
            assert_eq!(&text[r], expected);
        }
    }

    #[test]
    fn paragraph_keeps_complete_inline_calls_but_a_word_stays_inside() {
        let text = "foo\\strong[bar]baz$x$!";
        let literal = |range, row, kind| Site {
            paragraph: 0,
            row,
            range,
            kind,
            left: 0.,
            right: 0.,
            top: 0.,
            bottom: 0.,
        };
        let sites = [
            literal(0..3, 0, Kind::Literal),
            literal(11..12, 0, Kind::Literal),
            literal(3..15, 0, Kind::Embedding),
            literal(12..14, 1, Kind::Literal),
            literal(15..18, 1, Kind::Literal),
            literal(18..21, 1, Kind::Embedding),
            Site {
                paragraph: 1,
                ..literal(21..22, 2, Kind::Literal)
            },
        ];
        assert_eq!(Unit::Word.range(text, &sites, &sites[3]), Some(11..14));
        assert_eq!(Unit::Paragraph.range(text, &sites, &sites[3]), Some(0..21));
        assert_eq!(Unit::Word.range(text, &sites, &sites[2]), None);
        assert_eq!(extend(&(11..14), 0..3), (0..14, true));
        assert_eq!(extend(&(11..14), 15..18), (11..18, false));
        let slide = "\\slide[title]{body}";
        let sites = [
            literal(14..18, 0, Kind::Literal),
            literal(0..slide.len(), 0, Kind::Embedding),
        ];
        assert_eq!(
            Unit::Paragraph.range(slide, &sites, &sites[0]),
            Some(14..18)
        );
    }
}
