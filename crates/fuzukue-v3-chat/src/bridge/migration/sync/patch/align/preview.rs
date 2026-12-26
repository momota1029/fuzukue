//! Extra landmarks for viewing only. Reusing the same chapter in two
//! editions gives two printed locations but only one editable address.
//! The patch writer must keep using the stricter whole-document matcher.
use super::super::{Leaf, SHORT_DOCUMENT};
use super::{HashMap, Pair, Result, Token, WIDTH};

pub(in super::super) fn pairs<'a>(
    input: &[Token<'a>],
    output: &[Token<'a>],
    leaves: &[Leaf],
) -> Result<Vec<Pair>> {
    if input.len().max(output.len()) <= SHORT_DOCUMENT {
        return super::pairs(input, output);
    }
    let mut seen = HashMap::new();
    let first: Vec<_> = leaves
        .iter()
        .enumerate()
        .map(|(i, p)| *seen.entry((&p.path, p.start, p.end)).or_insert(i))
        .collect();
    if seen.len() == leaves.len() {
        return super::pairs(input, output);
    }
    let (a, b) = super::ids(input, output);
    let mut marks = super::landmarks(&a, &b);
    // Never displace a known unique landmark with a repeated one.
    let mut copies = shared(&a, &b, input, &first);
    copies.retain(|&(x, y)| {
        let n = marks.partition_point(|&(u, _)| u < x);
        (n == 0 || (marks[n - 1].0 + WIDTH <= x && marks[n - 1].1 + WIDTH <= y))
            && (n == marks.len() || (x + WIDTH <= marks[n].0 && y + WIDTH <= marks[n].1))
    });
    if !copies.is_empty() {
        marks.extend(super::chain(copies));
        marks.sort_unstable();
    }

    // Two editions can have almost identical surrounding text in separate
    // files. Search once more in disjoint gaps bounded by known locations.
    // A phrase must be unique in its own gap on both sides.
    let mut local = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (x, y) in marks.iter().copied().chain([(a.len(), b.len())]) {
        if !marks.is_empty() && x - i >= WIDTH && y - j >= WIDTH && (x - i) + (y - j) > 512 {
            local.extend(
                super::landmarks(&a[i..x], &b[j..y])
                    .into_iter()
                    .map(|(u, v)| (i + u, j + v)),
            );
        }
        if x < a.len() {
            local.push((x, y));
            i = x + WIDTH;
            j = y + WIDTH;
        }
    }
    Ok(super::around(&a, &b, local))
}

#[derive(Default)]
struct Occurrences {
    source: Vec<usize>,
    printed: Vec<usize>,
}

// Count matching windows at *all* offsets, including in unrelated files.
// Only accept copies with one source address, and either all appearances
// visible or just one (a deck can toggle different parts on each input).
fn shared(a: &[u32], b: &[u32], input: &[Token<'_>], first: &[usize]) -> Vec<Pair> {
    let mut index = HashMap::new();
    for (i, run) in a.chunks_exact(WIDTH).enumerate() {
        let leaf = input[i * WIDTH].leaf;
        if first[leaf] != leaf && input[i * WIDTH + WIDTH - 1].leaf == leaf {
            index.insert(run, Some(Occurrences::default()));
        }
    }
    for (i, run) in a.windows(WIDTH).enumerate() {
        let Some(slot) = index.get_mut(run) else {
            continue;
        };
        let Some(occ) = slot else {
            continue;
        };
        let token = input[i];
        if input[i + WIDTH - 1].leaf != token.leaf
            || occ.source.first().is_some_and(|&start| {
                let prev = input[start];
                first[prev.leaf] != first[token.leaf] || prev.offset != token.offset
            })
        {
            *slot = None;
        } else {
            occ.source.push(i);
        }
    }
    for (i, run) in b.windows(WIDTH).enumerate() {
        if let Some(Some(occ)) = index.get_mut(run) {
            if occ.printed.len() <= occ.source.len() {
                occ.printed.push(i);
            }
        }
    }
    index
        .into_values()
        .flatten()
        .filter(|occ| occ.printed.len() == 1 || occ.printed.len() == occ.source.len())
        .flat_map(|occ| occ.source.into_iter().zip(occ.printed))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::super::{positions, tokens};
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn only_one_source_address_can_supply_multiple_printed_copies() -> Result<()> {
        let mut input = Vec::new();
        let text = "一二三四五六七八九十";
        for leaf in 0..2 {
            let mut copy = tokens(text, true)?;
            for token in &mut copy {
                token.leaf = leaf;
            }
            input.extend(copy);
        }
        let output = [input.clone(), input.clone()].concat();
        let (a, b) = super::super::ids(&input, &output);
        assert!(shared(&a, &a, &input, &[0, 1]).is_empty());
        assert!(shared(&a, &b, &input, &[0, 0]).is_empty());
        let mut matches = shared(&a, &a, &input, &[0, 0]);
        matches.sort_unstable();
        assert_eq!(matches, [(0, 0), (5, 5), (10, 10), (15, 15)]);
        Ok(())
    }

    #[test]
    fn two_editions_jump_to_text_after_silent_anchors() -> Result<()> {
        let paragraph = "二つの読み方に共通の結論を述べる。";
        let chapter = format!("\\label{{chapter-sample}}\n{paragraph}");
        let padding = r"\R ".repeat(SHORT_DOCUMENT);
        let files = BTreeMap::from([
            ("part.tex".into(), chapter),
            ("commands.tex".into(), padding),
        ]);
        let leaf = |path: &str| Leaf {
            path: path.to_string(),
            start: 0,
            end: files[path].len(),
        };
        let leaves = [leaf("commands.tex"), leaf("part.tex"), leaf("part.tex")];
        let text = format!("---\n...\n{}\n\\anchor(\"one:chapter-sample\")\n{paragraph}\n\\newpage()\n\\anchor(\"two:chapter-sample\")\n{paragraph}\n", "bb(R) ".repeat(SHORT_DOCUMENT));
        let doc = fuzukue_v3::math::for_composer(&text);
        let result = positions(&doc, &files, &leaves, &serde_json::Value::Null)?;
        let first = doc.text.find(paragraph).unwrap();
        let second = doc.text.rfind(paragraph).unwrap();
        assert!(first < second);
        assert_eq!(result.first[1].map(|s| s.0), Some(first));
        assert_eq!(result.first[2].map(|s| s.0), Some(second));
        Ok(())
    }
}
