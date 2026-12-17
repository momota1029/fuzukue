use crate::{
    valid_document_text, DocumentEditConflict, DocumentEditPreview, DocumentEditProposal,
    DocumentRange, DocumentSnapshot,
};
use std::ops::Range;

/// Merge a proposal with the latest disk or editor-buffer snapshot. Changes
/// shared by both writers are kept from current and returned for review.
pub fn preview_document_edit(
    base: &DocumentSnapshot,
    proposal: &DocumentEditProposal,
    current: &DocumentSnapshot,
) -> Option<DocumentEditPreview> {
    if base.revision != proposal.base_revision
        || !base.is_valid()
        || !current.is_valid()
        || !valid_document_text(&proposal.text)
    {
        return None;
    }
    let (text, conflicts) = if current.text == base.text {
        (proposal.text.clone(), Vec::new())
    } else if current.text == proposal.text || proposal.text == base.text {
        (current.text.clone(), Vec::new())
    } else {
        merge(&base.text, &current.text, &proposal.text)
    };
    // Disjoint insertions can overflow even with three valid inputs. Also
    // bound conflict metadata and the combined JSON escaping of small hunks.
    // Withhold the entire proposal in those cases, retaining both exact texts.
    if text.len() > crate::MAX_DOCUMENT_BYTES || conflicts.len() > 1024
        || (conflicts.len() > 1 && conflicts.iter().map(|c| c.proposed_text.len()).sum::<usize>()
            > crate::LEGACY_DOCUMENT_BYTES)
    {
        return Some(DocumentEditPreview {
            current_revision: current.revision.clone(),
            text: current.text.clone(),
            conflicts: vec![DocumentEditConflict {
                base_range: DocumentRange { start: 0, end: base.text.len() },
                proposed_text: proposal.text.clone(),
            }],
        });
    }
    Some(DocumentEditPreview {
        current_revision: current.revision.clone(),
        text,
        conflicts,
    })
}

#[derive(PartialEq, Eq)]
struct Change<'a> {
    base: Range<usize>,
    replacement: &'a str,
}

impl Change<'_> {
    fn overlaps(&self, other: &Self) -> bool {
        if self.base.is_empty() || other.base.is_empty() {
            // Review insertions sharing a boundary with another change rather
            // than guessing which side of the changed text they belong on.
            self.base.start <= other.base.end && other.base.start <= self.base.end
        } else {
            self.base.start < other.base.end && other.base.start < self.base.end
        }
    }
}

fn merge(base: &str, current: &str, proposed: &str) -> (String, Vec<DocumentEditConflict>) {
    let original = Lines::new(base);
    let human = changes(&original, &Lines::new(current));
    let proposed = changes(&original, &Lines::new(proposed));
    let mut conflicts = Vec::new();
    let mut combined = Vec::new();
    let mut first = 0;
    for edit in proposed {
        while first < human.len()
            && human[first].base.end <= edit.base.start
            && !human[first].overlaps(&edit)
        {
            first += 1;
        }
        let mut overlapping = human[first..]
            .iter()
            .take_while(|change| change.base.start <= edit.base.end)
            .filter(|change| change.overlaps(&edit));
        match overlapping.next() {
            None => combined.push(edit),
            Some(change) if *change == edit && overlapping.next().is_none() => {}
            Some(_) => conflicts.push(DocumentEditConflict {
                base_range: DocumentRange {
                    start: edit.base.start,
                    end: edit.base.end,
                },
                proposed_text: edit.replacement.to_owned(),
            }),
        }
    }
    combined.extend(human);
    combined.sort_by_key(|change| change.base.start);
    let mut text = String::new();
    let mut cursor = 0;
    for change in combined {
        text.push_str(&base[cursor..change.base.start]);
        text.push_str(change.replacement);
        cursor = change.base.end;
    }
    text.push_str(&base[cursor..]);
    (text, conflicts)
}

struct Lines<'a> {
    text: &'a str,
    lines: Vec<&'a str>,
    offsets: Vec<usize>,
}

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        let lines: Vec<_> = text.split_inclusive('\n').collect();
        let mut offsets = vec![0];
        for line in &lines {
            offsets.push(offsets.last().unwrap() + line.len());
        }
        Self {
            text,
            lines,
            offsets,
        }
    }
}

fn changes<'a>(base: &Lines<'_>, edited: &Lines<'a>) -> Vec<Change<'a>> {
    let start = base
        .lines
        .iter()
        .zip(&edited.lines)
        .take_while(|(left, right)| left == right)
        .count();
    let end = base.lines[start..]
        .iter()
        .rev()
        .zip(edited.lines[start..].iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    let left = &base.lines[start..base.lines.len() - end];
    let right = &edited.lines[start..edited.lines.len() - end];
    let change = |before: Range<usize>, after: Range<usize>| {
        let mut base_range = base.offsets[start + before.start]..base.offsets[start + before.end];
        let after_range = edited.offsets[start + after.start]..edited.offsets[start + after.end];
        let mut replacement = &edited.text[after_range];
        if before.len() == 1 && after.len() == 1 {
            let old = &base.text[base_range.clone()];
            let prefix = matching_bytes(old.chars(), replacement.chars());
            let suffix = matching_bytes(
                old[prefix..].chars().rev(),
                replacement[prefix..].chars().rev(),
            );
            base_range.start += prefix;
            base_range.end -= suffix;
            replacement = &replacement[prefix..replacement.len() - suffix];
        }
        Change {
            base: base_range,
            replacement,
        }
    };
    if left.is_empty() && right.is_empty() {
        return Vec::new();
    }
    // Limit the LCS table to 4 MiB. A larger changed region is reviewed as a
    // single hunk on overlap, which still preserves the latest text.
    let stride = right.len() + 1;
    let cells = (left.len() + 1).saturating_mul(stride);
    if cells > 1_048_576 || left.is_empty() || right.is_empty() {
        return vec![change(0..left.len(), 0..right.len())];
    }
    let mut lengths = vec![0u32; cells];
    for i in (0..left.len()).rev() {
        for j in (0..right.len()).rev() {
            let k = i * stride + j;
            lengths[k] = if left[i] == right[j] {
                1 + lengths[k + stride + 1]
            } else {
                lengths[k + stride].max(lengths[k + 1])
            };
        }
    }
    let mut result = Vec::new();
    let mut push = |before: Range<usize>, after: Range<usize>| {
        if before.len() == after.len() {
            // Equal still-unmatched lines pair positionally, so an overlapping
            // replacement does not also withhold its clean neighboring lines.
            for (old, new) in before.zip(after) {
                result.push(change(old..old + 1, new..new + 1));
            }
        } else {
            result.push(change(before, after));
        }
    };
    let (mut i, mut j) = (0, 0);
    let (mut from, mut to) = (0, 0);
    while i < left.len() && j < right.len() {
        let k = i * stride + j;
        if left[i] == right[j] {
            if from != i || to != j {
                push(from..i, to..j);
            }
            i += 1;
            j += 1;
            (from, to) = (i, j);
        } else if lengths[k + stride] >= lengths[k + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    if from != left.len() || to != right.len() {
        push(from..left.len(), to..right.len());
    }
    result
}

fn matching_bytes(left: impl Iterator<Item = char>, right: impl Iterator<Item = char>) -> usize {
    left.zip(right)
        .take_while(|(left, right)| left == right)
        .map(|(ch, _)| ch.len_utf8())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(base: &str, human: &str, proposal: &str) -> DocumentEditPreview {
        let base = DocumentSnapshot::new(base.into());
        preview_document_edit(
            &base,
            &DocumentEditProposal {
                base_revision: base.revision.clone(),
                text: proposal.into(),
            },
            &DocumentSnapshot::new(human.into()),
        )
        .unwrap()
    }

    #[test]
    fn merges_adjacent_lines_and_non_overlapping_unicode_on_the_same_line() {
        let result = preview(
            "猫 red fox\r\nheading\r\nlast",
            "犬 red fox\r\nmy heading\r\nlast",
            "猫 red bird\r\nnew heading\r\nfinish",
        );
        assert_eq!(result.text, "犬 red bird\r\nmy heading\r\nfinish");
        assert_eq!(result.conflicts.len(), 1);
        assert_eq!(result.conflicts[0].proposed_text, "new ");
    }

    #[test]
    fn same_insertion_is_already_applied_and_different_insertions_need_review() {
        let combined = preview("head\ntail\n", "head\nhuman\ntail\n", "head\nagent\ntail\n");
        assert_eq!(combined.text, "head\nhuman\ntail\n");
        assert_eq!(
            combined.conflicts[0].base_range,
            DocumentRange { start: 5, end: 5 }
        );
        assert_eq!(combined.conflicts[0].proposed_text, "agent\n");

        let same = preview("head\ntail\n", "head\nsame\ntail\n", "head\nsame\nend\n");
        // The proposal's combined insertion and replacement is one hunk,
        // so review it without duplicating the insertion.
        assert_eq!(same.text, "head\nsame\ntail\n");
        assert_eq!(same.conflicts.len(), 1);
    }

    #[test]
    fn refuses_a_proposal_against_different_bytes() {
        let base = DocumentSnapshot::new("base".into());
        let proposal = DocumentEditProposal {
            base_revision: "other".into(),
            text: "edit".into(),
        };
        assert!(preview_document_edit(&base, &proposal, &base).is_none());
    }
}
