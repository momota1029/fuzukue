//! Literal matches across a large TeX document and its projection. The
//! source and draft may differ in every formula. Do not let a generated
//! table or an opaque preamble exhaust the search for all later chapters.
use super::{diff, Algorithm, DiffTag, Result, Token};
use std::collections::HashMap;

pub(super) mod preview;

type Pair = (usize, usize);

pub(super) fn pairs<'a>(a: &[Token<'a>], b: &[Token<'a>]) -> Result<Vec<Pair>> {
    if a.len().max(b.len()) <= super::SHORT_DOCUMENT {
        return Ok(diff(a, b)?
            .into_iter()
            .filter(|op| op.tag() == DiffTag::Equal)
            .flat_map(|op| op.old_range().zip(op.new_range()))
            .collect());
    }

    let (a, b) = ids(a, b);
    Ok(partition(&a, &b))
}

fn ids<'a>(a: &[Token<'a>], b: &[Token<'a>]) -> (Vec<u32>, Vec<u32>) {
    // Intern once. Comparing windows of small integer IDs bounds the cost
    // even when one command name or a listing token is extremely long.
    let mut ids = HashMap::new();
    let mut encode = |tokens: &[Token<'a>]| -> Vec<u32> {
        tokens
            .iter()
            .map(|token| {
                let next = ids.len() as u32;
                *ids.entry(token.value).or_insert(next)
            })
            .collect()
    };
    (encode(a), encode(b))
}

// Index only disjoint phrases on the left, but check uniqueness at *all*
// starting positions in both streams. Never use the nth occurrence of a
// repeated phrase as a landmark.
const WIDTH: usize = 5;
const NONE: usize = usize::MAX;
fn landmarks(a: &[u32], b: &[u32]) -> Vec<Pair> {
    let mut index: HashMap<&[u32], Pair> = a
        .chunks_exact(WIDTH)
        .enumerate()
        .map(|(i, run)| (run, (i * WIDTH, NONE)))
        .collect();
    for (i, run) in a.windows(WIDTH).enumerate() {
        if let Some((start, _)) = index.get_mut(run) {
            if *start != i {
                *start = NONE;
            }
        }
    }
    for (j, run) in b.windows(WIDTH).enumerate() {
        if let Some((start, end)) = index.get_mut(run) {
            if *end != NONE {
                *start = NONE;
            }
            *end = j;
        }
    }
    let matches: Vec<_> = index
        .into_values()
        .filter(|&(x, y)| x != NONE && y != NONE)
        .collect();
    chain(matches)
}

fn chain(mut matches: Vec<Pair>) -> Vec<Pair> {
    matches.sort_unstable();
    // There can be moves (especially in front matter). Keep the longest
    // chain in reading order and drop any overlapping windows.
    let mut tails: Vec<usize> = Vec::new();
    let mut prev = vec![NONE; matches.len()];
    for (i, &(_, y)) in matches.iter().enumerate() {
        let k = tails.partition_point(|&j| matches[j].1 < y);
        if k > 0 {
            prev[i] = tails[k - 1];
        }
        if k == tails.len() {
            tails.push(i);
        } else {
            tails[k] = i;
        }
    }
    let mut chain = Vec::with_capacity(tails.len());
    let mut i = tails.last().copied().unwrap_or(NONE);
    let mut next = (NONE, NONE);
    while i != NONE {
        let (x, y) = matches[i];
        if x + WIDTH <= next.0 && y + WIDTH <= next.1 {
            chain.push((x, y));
            next = (x, y);
        }
        i = prev[i];
    }
    chain.reverse();
    chain
}

fn partition(a: &[u32], b: &[u32]) -> Vec<Pair> {
    around(a, b, landmarks(a, b))
}

fn around(a: &[u32], b: &[u32], marks: Vec<Pair>) -> Vec<Pair> {
    let mut pairs = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (x, y) in marks.into_iter().chain([(a.len(), b.len())]) {
        while i < x && j < y && a[i] == b[j] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        }
        let (mut p, mut q) = (x, y);
        while p > i && q > j && a[p - 1] == b[q - 1] {
            p -= 1;
            q -= 1;
        }
        // Only search small gaps. Larger unmatched passages stay unlinked.
        // A write still requires a unique source range and re-import.
        if i < p && j < q && (p - i) + (q - j) <= 512 {
            for op in similar::capture_diff_slices(Algorithm::Myers, &a[i..p], &b[j..q]) {
                if op.tag() == DiffTag::Equal {
                    pairs.extend(
                        op.old_range()
                            .zip(op.new_range())
                            .map(|(l, r)| (i + l, j + r)),
                    );
                }
            }
        }
        pairs.extend((p..x).zip(q..y));
        if x == a.len() {
            break;
        }
        i = x + WIDTH;
        j = y + WIDTH;
        pairs.extend((x..i).zip(y..j));
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moved_overlapping_and_repeated_phrases_never_cross() {
        let a: Vec<u32> = (0..40).collect();
        let mut b: Vec<u32> = (20..35).chain(0..20).chain(15..20).chain(35..40).collect();
        let points = landmarks(&a, &b);
        assert!(!points.is_empty());
        assert!(!points.iter().any(|p| p.0 == 15));
        let mut dup = a.clone();
        dup.extend(13..21);
        assert!(!landmarks(&dup, &a).iter().any(|p| p.0 == 15));
        b.splice(0..3, [1, 2, 3, 4]);
        let matches = partition(&a, &b);
        assert!(matches.iter().all(|&(i, j)| a[i] == b[j]));
        assert!(matches
            .windows(2)
            .all(|m| m[0].0 < m[1].0 && m[0].1 < m[1].1));
    }

    #[test]
    fn late_chapter_survives_a_large_unrelated_middle() {
        let end: Vec<u32> = (20..65).collect();
        let mut a = vec![0; 500_001];
        let mut b = vec![1; 510_007];
        a.extend(&end);
        b.extend(&end);
        a.push(0);
        b.push(1);
        let expected: Vec<_> = (500_001..500_046).zip(510_007..510_052).collect();
        assert_eq!(partition(&a, &b), expected);
    }

    #[test]
    fn preview_and_write_an_edit_in_the_last_split_file() -> Result<()> {
        use super::super::{positions, transfer, Leaf};
        use std::collections::BTreeMap;
        let chapter = "終章の結論は次の通り。";
        let files = BTreeMap::from([
            ("first.tex".to_owned(), r"\R ".repeat(18_000)),
            (
                "last.tex".to_owned(),
                format!("\\chapter{{{chapter}}}\\label{{last}}"),
            ),
        ]);
        let leaves: Vec<_> = files
            .iter()
            .map(|(path, text)| Leaf {
                path: path.clone(),
                start: 0,
                end: text.len(),
            })
            .collect();
        let before = format!("---\n...\n{}\n#:last {chapter}\n", "bb(R) ".repeat(18_000));
        let notation = fuzukue_v3::math::for_composer(&before);
        let map = serde_json::Value::Null;
        let spans = positions(&notation, &files, &leaves, &map)?.spans;
        let src = files["last.tex"].find("結論").unwrap();
        let dst = notation.text.find("結論").unwrap();
        assert!(spans["last.tex"]
            .iter()
            .any(|&[a, b, c, d]| (a..b).contains(&src)
                && (c..d).contains(&dst)
                && src - a == dst - c));
        let after = before.replace("結論", "要点");
        let edits = transfer(&before, &after, &files, &leaves, false, &map)?;
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].path, "last.tex");
        assert_eq!(edits[0].start, src);
        assert_eq!(edits[0].end, src + "結論".len());
        assert_eq!(edits[0].text, "要点");
        Ok(())
    }
}
