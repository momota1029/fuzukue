use std::ops::Range;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaretMotion {
    #[default]
    Step,
    Jump,
    Edit(usize),
}

impl CaretMotion {
    pub(crate) fn opens(
        self,
        span: &Range<usize>,
        carets: impl Iterator<Item = usize>,
        marked: Option<&Range<usize>>,
        was_open: bool,
    ) -> bool {
        let touches = |offset| span.start <= offset && offset <= span.end;
        marked.is_some_and(|range| range.start <= span.end && span.start <= range.end)
            || match self {
                Self::Jump => was_open && carets.into_iter().any(touches),
                Self::Step => carets.into_iter().any(touches),
                Self::Edit(before) => touches(before) || carets.into_iter().any(touches),
            }
    }
}

pub(crate) fn marker_touched(range: &Range<usize>, carets: impl Iterator<Item = usize>) -> bool {
    CaretMotion::Step.opens(range, carets, None, false)
}

/// Map the intersection with a source selection onto the closed formula width.
pub(crate) fn selection_fraction(
    span: &Range<usize>,
    selection: Range<usize>,
) -> Option<Range<f32>> {
    let start = selection.start.max(span.start);
    let end = selection.end.min(span.end);
    if start >= end {
        return None;
    }
    let fraction = |offset| (offset - span.start) as f32 / span.len() as f32;
    Some(fraction(start)..fraction(end))
}

#[cfg(test)]
mod tests {
    use super::CaretMotion::*;

    #[test]
    fn markdown_symbols_reveal_only_at_their_own_boundaries() {
        // [**bold**](url), a list marker and a code span exercise touching
        // neighboring, multi-byte and disjoint sources independently.
        let symbols = [0..1, 1..3, 7..9, 9..15, 16..18, 20..21, 25..26];
        let visible = |caret| {
            symbols
                .iter()
                .enumerate()
                .filter_map(|(index, range)| {
                    super::marker_touched(range, [caret].into_iter()).then_some(index)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(visible(0), [0]);
        assert_eq!(visible(1), [0, 1]);
        assert_eq!(visible(2), [1]);
        assert_eq!(visible(3), [1]);
        assert!(visible(4).is_empty());
        assert_eq!(visible(9), [2, 3]);
        assert_eq!(visible(17), [4]);
        assert_eq!(visible(18), [4]);
        assert!(visible(19).is_empty());
        assert_eq!(visible(20), [5]);
        assert!(visible(23).is_empty());
        assert_eq!(visible(26), [6]);
        assert!(visible(27).is_empty());
    }

    #[test]
    fn contact_includes_delimiter_edges() {
        let formula = 8..23;
        for caret in 7..=24 {
            assert_eq!(
                Step.opens(&formula, [caret].into_iter(), None, false),
                (8..=23).contains(&caret)
            );
        }
    }

    #[test]
    fn jump_and_undo_wait_for_the_next_move_or_edit() {
        let formula = 8..23;
        for caret in [8, 12, 23] {
            assert!(!Jump.opens(&formula, [caret].into_iter(), None, false));
            assert!(Jump.opens(&formula, [caret].into_iter(), None, true));
            assert!(Step.opens(&formula, [caret].into_iter(), None, false));
            assert!(Edit(caret).opens(&formula, [24].into_iter(), None, false));
        }
    }

    #[test]
    fn closed_selection_projects_the_original_byte_range() {
        let text = r"文 $x^2$ と \(y\)";
        let start = text.find('$').unwrap();
        let span = start..start + "$x^2$".len();
        let selection = start + 1..start + 4;
        assert_eq!(text.get(selection.clone()), Some("x^2"));
        assert_eq!(super::selection_fraction(&span, selection), Some(0.2..0.8));
        assert_eq!(
            super::selection_fraction(&span, 0..text.len()),
            Some(0.0..1.0)
        );
        assert_eq!(super::selection_fraction(&span, 0..start), None);
        assert_eq!(super::selection_fraction(&span, span.end..span.end), None);
    }

    #[test]
    fn marked_text_keeps_the_formula_open_across_updates() {
        for marked in [23..23, 23..26, 23..29] {
            assert!(Jump.opens(&(8..23), [marked.end].into_iter(), Some(&marked), false));
            assert!(!Jump.opens(&(0..7), [marked.end].into_iter(), Some(&marked), false));
        }
        assert!(Step.opens(&(11..26), [10].into_iter(), Some(&(8..11)), false));
    }
}
