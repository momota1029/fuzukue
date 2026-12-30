//! Three-way merge against the last synchronized source. Never put conflict
//! markers into a manuscript. Both choices retain the uncontested edits.

mod document;

use similar::{
    algorithms::{diff_slices_deadline, Capture, Replace},
    Algorithm, DiffOp, DiffTag,
};
use std::{
    ops::Range,
    time::{Duration, Instant},
};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merge {
    Clean(String),
    Conflict { local: String, remote: String },
}

/// Take each disputed span from the same side for a single document choice.
#[cfg(test)]
pub fn reconcile(base: &str, local: &str, remote: &str) -> Merge {
    let mut parts = chunks(base, local, remote);
    if parts.len() == 1 {
        return parts.pop().unwrap();
    }
    let mut local = String::new();
    let mut remote = String::new();
    for part in parts {
        match part {
            Merge::Clean(text) => {
                local.push_str(&text);
                remote.push_str(&text);
            }
            Merge::Conflict {
                local: a,
                remote: b,
            } => {
                local.push_str(&a);
                remote.push_str(&b);
            }
        }
    }
    Merge::Conflict { local, remote }
}

/// Carry a UTF-8 byte selection across a synchronization. The caller retains
/// the selection direction. Insertions touching either end stay outside a
/// selection. A caret follows the original text on its right.
pub fn relocate(old: &str, new: &str, selection: Range<usize>) -> Range<usize> {
    let range = snap(old, selection);
    let caret = range.is_empty();
    let start = range.start;
    let end = range.end;

    // Check through the end of the line. An inserted heading can start
    // with the same '#' as the heading at the caret.
    let through = old[end..].find('\n').map_or(old.len(), |i| end + i + 1);
    if new.starts_with(&old[..through]) {
        return snap(new, range);
    }
    if new.ends_with(&old[start..]) {
        let from_end = |pos| new.len() - (old.len() - pos);
        return snap(new, from_end(start)..from_end(end));
    }

    // Use the same line and grapheme anchors as the merge. Never apply a
    // partial diff. Relocating a cursor need not stall a frame for a rewrite.
    let mut edits = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(15);
    if old.len().max(new.len()) > 1 << 20
        || changes(
            &mut edits,
            old,
            new,
            0,
            false,
            Level::Lines(false),
            deadline,
        )
        .is_none()
    {
        // A unique unchanged paragraph is still a useful anchor. Otherwise
        // retain the nearest valid byte offsets.
        let line = old[..start].rfind('\n').map_or(0, |i| i + 1);
        let mut matches = new.match_indices(&old[line..through]);
        if let (Some((at, _)), None) = (matches.next(), matches.next()) {
            return snap(new, at + (start - line)..at + (end - line));
        }
        return snap(new, range);
    }
    let project = |at: usize, left: bool| {
        let mut pos = at;
        for edit in &edits {
            let span = &edit.range;
            if at < span.start || (at == span.start && (!left || !span.is_empty())) {
                break;
            }
            if at < span.end {
                // An endpoint inside replaced text moves to its outer edge.
                return pos - (at - span.start)
                    + if left && !caret {
                        0
                    } else {
                        edit.replacement.len()
                    };
            }
            pos = pos - span.len() + edit.replacement.len();
        }
        pos
    };
    let a = project(start, true);
    let b = if caret { a } else { project(end, false) };
    snap(new, a..b)
}

fn snap(text: &str, range: Range<usize>) -> Range<usize> {
    let boundary = |offset: usize, forward: bool| {
        let mut p = offset.min(text.len());
        while !text.is_char_boundary(p) {
            if forward {
                p += 1;
            } else {
                p -= 1;
            }
        }
        let mut cursor = GraphemeCursor::new(p, text.len(), true);
        if cursor.is_boundary(text, 0).unwrap_or(false) {
            p
        } else if forward {
            cursor
                .next_boundary(text, 0)
                .ok()
                .flatten()
                .unwrap_or(text.len())
        } else {
            cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(0)
        }
    };
    let start = boundary(range.start, false);
    let end = if range.is_empty() {
        start
    } else {
        boundary(range.end, true)
    };
    start..end
}

/// For individual decisions, concatenate clean spans and one choice per conflict.
pub fn chunks(base: &str, local: &str, remote: &str) -> Vec<Merge> {
    merge_parts(base, local, remote, false)
}

/// TeX and Yumark contributors may rewrite a whole identifier or word in
/// different ways. Never splice the prefix of one spelling onto the end
/// of another. For example short -> long and short -> tiny must expose
/// the two complete choices, even though short and tiny share a t.
pub fn manuscript_chunks(base: &str, local: &str, remote: &str) -> Vec<Merge> {
    if let Some(parts) = document::chunks(base, local, remote) {
        return parts;
    }
    merge_parts(base, local, remote, true)
}

fn merge_parts(base: &str, local: &str, remote: &str, words: bool) -> Vec<Merge> {
    if local == remote || remote == base {
        return vec![Merge::Clean(local.to_owned())];
    }
    if local == base {
        return vec![Merge::Clean(remote.to_owned())];
    }
    // A partial or timed-out diff cannot justify an automatic merge.
    let deadline = Instant::now() + Duration::from_millis(if words { 2000 } else { 75 });
    try_merge(base, local, remote, words, deadline).unwrap_or_else(|| {
        vec![Merge::Conflict {
            local: local.to_owned(),
            remote: remote.to_owned(),
        }]
    })
}

// Bound the diff's working set separately from the manuscript size.
// first anchor on whole lines, then segment only the changed runs.
const MAX_TOKENS: usize = 65_536;
const MAX_EDITS: usize = 4096;

struct Edit<'a> {
    local: bool,
    range: Range<usize>, // actual byte range in the base
    replacement: &'a str,
    // Positions between characters are even, characters are odd. This lets
    // adjacent replacements commute while two inserts at one gap conflict.
    footprint: Range<usize>,
}

fn boundaries(tokens: &[&str]) -> Vec<usize> {
    let mut bytes = 0;
    std::iter::once(0)
        .chain(tokens.iter().map(|s| {
            bytes += s.len();
            bytes
        }))
        .collect()
}

type Hunk = (Range<usize>, Range<usize>);

fn hunks(old: &[&str], new: &[&str], ops: &[DiffOp]) -> Vec<Hunk> {
    let mut out = Vec::new();
    // Prefer substitutions to moving a repeated letter when both alignments
    // preserve the same number of tokens (e.g. "aaab" -> "aXac").
    if old.len() == new.len()
        && old.iter().zip(new).filter(|(a, b)| a == b).count()
            == ops
                .iter()
                .filter(|op| op.tag() == DiffTag::Equal)
                .map(|op| op.old_range().len())
                .sum::<usize>()
    {
        let mut i = 0;
        while i < old.len() {
            let start = i;
            while i < old.len() && old[i] != new[i] {
                i += 1;
            }
            if start != i {
                out.push((start..i, start..i));
            }
            i += 1;
        }
        return out;
    }
    for op in ops {
        let (kind, a, b) = op.as_tag_tuple();
        if kind == DiffTag::Equal {
            continue;
        }
        // In "前同同同" -> "先同同", Myers may replace "前同" by "先".
        // Separate the ambiguous deletion from the neighbouring substitution.
        if kind == DiffTag::Replace && a.len() != b.len() {
            let (s, r) = if a.len() > b.len() {
                (old, &a)
            } else {
                (new, &b)
            };
            let d = a.len().abs_diff(b.len());
            let n = a.len().min(b.len());
            let split = if r.end + d <= s.len() && s[r.end - d..r.end] == s[r.end..r.end + d] {
                Some((a.start + n, b.start + n))
            } else if r.start >= d && s[r.start - d..r.start] == s[r.start..r.start + d] {
                Some((a.end - n, b.end - n))
            } else {
                None
            };
            if let Some((i, j)) = split {
                out.push((a.start..i, b.start..j));
                out.push((i..a.end, j..b.end));
                continue;
            }
        }
        out.push((a, b));
    }
    out
}

#[derive(Clone, Copy)]
enum Level {
    Lines(bool),
    Words,
    Graphemes,
}

fn changes<'a>(
    edits: &mut Vec<Edit<'a>>,
    base: &str,
    text: &'a str,
    offset: usize,
    local: bool,
    level: Level,
    deadline: Instant,
) -> Option<()> {
    fn tokens(s: &str, level: Level) -> Option<Vec<&str>> {
        let v: Vec<_> = match level {
            Level::Lines(_) => s.split_inclusive('\n').take(MAX_TOKENS + 1).collect(),
            Level::Words => s.split_word_bounds().take(MAX_TOKENS + 1).collect(),
            Level::Graphemes => s.graphemes(true).take(MAX_TOKENS + 1).collect(),
        };
        (v.len() <= MAX_TOKENS).then_some(v)
    }
    let old = tokens(base, level)?;
    let new = tokens(text, level)?;
    let mut diff = Replace::new(Capture::new());
    diff_slices_deadline(Algorithm::Myers, &mut diff, &old, &new, Some(deadline)).ok()?;
    let ops = diff.into_inner().into_ops();
    if Instant::now() >= deadline || ops.len() > MAX_EDITS * 2 + 1 {
        return None;
    }

    let before = boundaries(&old);
    let after = boundaries(&new);
    let hunks = hunks(&old, &new, &ops);
    for (i, (a, b)) in hunks.iter().enumerate() {
        let range = offset + before[a.start]..offset + before[a.end];
        let replacement = &text[after[b.start]..after[b.end]];
        if let (Level::Lines(words), false, false) = (level, a.is_empty(), b.is_empty()) {
            changes(
                edits,
                &base[before[a.start]..before[a.end]],
                replacement,
                range.start,
                local,
                if words {
                    Level::Words
                } else {
                    Level::Graphemes
                },
                deadline,
            )?;
            continue;
        }
        if edits.len() >= MAX_EDITS {
            return None;
        }

        // In a repeated run, "aaa" -> "aa" could remove any one of the
        // three. Reserve every equivalent position, not just Myers' tie
        // break. Only walk the unchanged neighbours of this edit.
        let (mut start, mut end) = (a.start, a.end);
        if a.is_empty() || b.is_empty() {
            let left = if i == 0 { 0 } else { hunks[i - 1].0.end };
            let right = hunks.get(i + 1).map_or(old.len(), |(r, _)| r.start);
            for n in 1..=a.start - left {
                if old[a.end - n] != new[b.end - n] {
                    break;
                }
                start -= 1;
            }
            for n in 0..right - a.end {
                if old[a.start + n] != new[b.start + n] {
                    break;
                }
                end += 1;
            }
        }
        let edge = usize::from(!a.is_empty());
        edits.push(Edit {
            local,
            range,
            replacement,
            footprint: (offset + before[start]) * 2 + edge..(offset + before[end]) * 2 + 1 - edge,
        });
    }
    Some(())
}

fn try_merge(
    base: &str,
    local: &str,
    remote: &str,
    words: bool,
    deadline: Instant,
) -> Option<Vec<Merge>> {
    if [base, local, remote]
        .iter()
        .any(|s| s.len() > if words { 4 << 20 } else { 1 << 20 })
    {
        return None;
    }
    let mut edits = Vec::new();
    changes(
        &mut edits,
        base,
        local,
        0,
        true,
        Level::Lines(words),
        deadline,
    )?;
    changes(
        &mut edits,
        base,
        remote,
        0,
        false,
        Level::Lines(words),
        deadline,
    )?;
    edits.sort_by_key(|e| e.footprint.start);

    let mut parts = Vec::new();
    let mut clean = String::new();
    let mut pos = 0;
    let mut remaining = edits.as_mut_slice();
    while !remaining.is_empty() {
        // A replacement may cover several smaller edits on the other side.
        // Resolve that connected component once, in original source order.
        let mut end = remaining[0].footprint.end;
        let mut n = 1;
        while n < remaining.len() && remaining[n].footprint.start < end {
            end = end.max(remaining[n].footprint.end);
            n += 1;
        }
        let (group, tail) = remaining.split_at_mut(n);
        remaining = tail;
        group.sort_by_key(|e| (e.range.start, e.range.end));
        let start = group[0].range.start;
        clean.push_str(&base[pos..start]);
        pos = group.iter().map(|e| e.range.end).max()?;
        let render = |local| {
            let mut out = String::new();
            let mut last = start;
            for edit in group.iter().filter(|e| e.local == local) {
                out.push_str(&base[last..edit.range.start]);
                out.push_str(edit.replacement);
                last = edit.range.end;
            }
            out.push_str(&base[last..pos]);
            out
        };
        let a = render(true);
        let b = render(false);
        if a == b || b == base[start..pos] {
            clean.push_str(&a);
        } else if a == base[start..pos] {
            clean.push_str(&b);
        } else {
            if !clean.is_empty() {
                parts.push(Merge::Clean(std::mem::take(&mut clean)));
            }
            parts.push(Merge::Conflict {
                local: a,
                remote: b,
            });
        }
    }
    clean.push_str(&base[pos..]);
    if !clean.is_empty() || parts.is_empty() {
        parts.push(Merge::Clean(clean));
    }
    Some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(text: &str) -> Merge {
        Merge::Clean(text.into())
    }
    fn conflict(a: &str, b: &str) -> Merge {
        Merge::Conflict {
            local: a.into(),
            remote: b.into(),
        }
    }

    fn check(base: &str, local: &str, remote: &str, expected: Merge) {
        assert_eq!(reconcile(base, local, remote), expected);
        let inverse = match expected {
            Merge::Clean(_) => expected,
            Merge::Conflict { local, remote } => Merge::Conflict {
                local: remote,
                remote: local,
            },
        };
        assert_eq!(reconcile(base, remote, local), inverse);
    }

    #[test]
    fn cursor_tracks_its_paragraph_across_updates_on_both_sides() {
        let old = "前段\n日本語の本文\n次段";
        let select = |s: &str| {
            let start = s.find("本文").unwrap();
            start..start + "本文".len()
        };
        for new in [
            "追記\n前段\n日本語の本文\n次段",
            "前段\n日本語の本文\n次段\n追記",
            "表題と導入\n日本語の本文\nまとめと資料",
            "長い前書き\n日本語の新しい本文です。\n結び",
            "日本語の本文",
        ] {
            let range = select(old);
            let expected = select(new);
            assert_eq!(relocate(old, new, range.clone()), expected);
            let cursor = range.start + "本".len();
            let target = expected.start + "本".len();
            assert_eq!(relocate(old, new, cursor..cursor), target..target);
        }
    }

    #[test]
    fn insertion_affinity_and_deleted_selections() {
        let heading = "# 前書き\n";
        let at = heading.len();
        assert_eq!(
            relocate("# 本文", &format!("{heading}# 本文"), 0..0),
            at..at
        );
        assert_eq!(relocate("ab", "aXb", 1..1), 2..2);
        assert_eq!(relocate("ab", "Xab", 0..0), 1..1);
        assert_eq!(relocate("abc", "a[b]c", 1..2), 2..3);
        assert_eq!(relocate("abc", "aXYc", 1..2), 1..3);
        assert_eq!(relocate("abc", "ac", 1..2), 1..1);
        assert_eq!(relocate("abc", "", 1..2), 0..0);
        assert_eq!(relocate("", "新", 0..0), 0..0);
    }

    #[test]
    fn relocation_stays_on_grapheme_boundaries() {
        let combined = "か\u{3099}";
        let old = format!("x{combined}👩‍💻\r\ny");
        let new = format!("冒頭{combined}👩‍💻\r\n末尾");
        let a = "冒頭".len();
        assert_eq!(relocate(&old, &new, 2..4), a..a + combined.len());
        assert_eq!(relocate(&old, &new, 4..4), a..a);
        let cursor = new.len();
        assert_eq!(relocate(&old, &new, usize::MAX..usize::MAX), cursor..cursor);
        for offset in 0..=old.len() {
            let moved = relocate(&old, &new, offset..offset);
            assert!(moved.is_empty());
            assert!(
                moved.start == new.len()
                    || new.grapheme_indices(true).any(|(i, _)| i == moved.start)
            );
        }
    }

    #[test]
    fn relocation_falls_back_without_splitting_large_paragraphs() {
        let old = "山".repeat(MAX_TOKENS + 1);
        let new = format!("題\n{old}\n末");
        let at = "山".len() * 10;
        let next = "題\n".len() + at;
        assert_eq!(relocate(&old, &new, at..at), next..next);
    }

    #[test]
    fn independent_edits_within_a_line_and_across_lines() {
        check(
            "吾輩は猫である。",
            "私たちは猫である。",
            "吾輩は犬である。",
            clean("私たちは犬である。"),
        );
        check("abc", "aXc", "abY", clean("aXY"));
        check("abc", "a!bc", "aXc", clean("a!Xc"));
        check("abc", "a!bc", "a!bc", clean("a!bc"));
        check(
            "A\nB\nC\n",
            "A\nX\nB\nC\n",
            "A\nX\nB\nD\n",
            clean("A\nX\nB\nD\n"),
        );
        check("abc", "", "abc", clean(""));
        check("", "", "書き出し", clean("書き出し"));
        check(
            "一\r\n二\r\n三",
            "一\r\n追記\r\n二\r\n三",
            "一\r\n二\r\n結び\n",
            clean("一\r\n追記\r\n二\r\n結び\n"),
        );
    }

    #[test]
    fn conflict_choices_keep_agreed_and_one_sided_edits() {
        let base = "A1B2C3D";
        let local = "a1X2Y3D";
        let remote = "A1x2y3d";
        check(base, local, remote, conflict("a1X2Y3d", "a1x2y3d"));
        assert_eq!(
            chunks(base, local, remote),
            [
                clean("a1"),
                conflict("X", "x"),
                clean("2"),
                conflict("Y", "y"),
                clean("3d")
            ]
        );
        check("a-b-c", "A-B-c", "A-b-C", clean("A-B-C"));
        check("a-b-c", "A-B-c", "A-X-c", conflict("A-B-c", "A-X-c"));
    }

    #[test]
    fn insertion_and_deletion_conflicts_resolve_whole_connected_ranges() {
        check("ab", "a1b", "a2b", conflict("a1b", "a2b"));
        check("", "a", "b", conflict("a", "b"));
        check("abcde", "ae", "ab!cde", conflict("ae", "ab!cde"));
        check("abcdef", "af", "aBcDef!", conflict("af!", "aBcDef!"));
        check("abcde", "ae", "aXde", conflict("ae", "aXde"));
        check("abcdef", "abef", "abcXf", conflict("abef", "abcXf"));
    }

    #[test]
    fn indivisible_graphemes_and_ambiguous_repetitions() {
        check(
            "aか\u{3099}b",
            "aき\u{3099}b",
            "aか\u{309a}b",
            conflict("aき\u{3099}b", "aか\u{309a}b"),
        );
        check("👩‍💻", "👨‍💻", "👩‍🔬", conflict("👨‍💻", "👩‍🔬"));
        check("x\r\ny", "x\ny", "x\ry", conflict("x\ny", "x\ry"));
        check("aaaa", "aaa", "abaa", conflict("aaa", "abaa"));
        check("aaaa", "aaaaa", "abaaa", conflict("aaaaa", "abaaa"));
        check("同\n同\n", "同\n", "違\n同\n", conflict("同\n", "違\n同\n"));
        check("aaaa！", "abaa！", "aaac！", clean("abac！"));
        check(
            "前同同同後",
            "先同同後",
            "前同別同末",
            conflict("先同同末", "先同別同末"),
        );
    }

    #[test]
    fn incomplete_diffs_keep_both_inputs_intact() {
        let big = "a".repeat(MAX_TOKENS + 1);
        let local = format!("x{big}");
        let remote = format!("{big}y");
        check(&big, &local, &remote, conflict(&local, &remote));
        assert!(try_merge("abc", "xbc", "aby", false, Instant::now()).is_none());
    }

    #[test]
    fn manuscript_conflicts_offer_complete_alternatives() {
        assert_eq!(
            manuscript_chunks("is a short lemma", "was a long lemma", "is a tiny result"),
            vec![clean("was a "), conflict("long", "tiny"), clean(" result")]
        );
        assert_eq!(
            manuscript_chunks("第1節の結論", "第2節の結論", "第1節の仮説"),
            vec![clean("第2節の仮説")]
        );
    }
}
