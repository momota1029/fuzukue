//! A paragraph printed twice from the same file can have no unique
//! landmarks. For a write, require an exact literal phrase around the
//! edit, one physical source range and the same multiplicity on both
//! sides. This never uses a page position, the order of copies or a
//! match within just one chapter. The complete round trip is still
//! required: the same change must be reflected in every printed copy.
use super::{BTreeMap, DiffOp, Leaf, Token};
use std::collections::{HashMap, HashSet};

const WIDTH: usize = 8;

#[derive(Default)]
struct Claim {
    at: Option<usize>,
    source: usize,
    printed: usize,
}

// Bound the cost of hashing overlapping runs, including pathological
// files with a huge identifier or comment between adjacent tokens.
fn phrase<'a>(text: &'a str, tokens: &[Token<'_>]) -> Option<&'a str> {
    let begin = tokens[0].offset;
    let end = tokens[WIDTH - 1].end();
    if end > begin.saturating_add(160) {
        return None;
    }
    text.get(begin..end)
}

pub(super) fn fill(
    before: &str,
    old: &[Token<'_>],
    changes: &[DiffOp],
    raw: &[Token<'_>],
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    hits: &mut [Option<usize>],
) {
    let mut seen = HashSet::new();
    if old.len() < WIDTH
        || changes.iter().map(|op| op.old_range().len()).sum::<usize>() > super::SHORT_DOCUMENT
        || leaves
            .iter()
            .all(|p| seen.insert((&p.path, p.start, p.end)))
    {
        return;
    }

    // Index only the words needed by unplaced edits, including both
    // neighbours for insertions. Avoid a scan per edit in long books.
    let mut claims = HashMap::new();
    let mut wanted = Vec::new();
    for change in changes {
        let span = change.old_range();
        let start = span.start.saturating_sub(1);
        let end = (span.end + 1).min(old.len());
        if hits[start..end].iter().all(Option::is_some) {
            continue;
        }
        for i in start.saturating_sub(WIDTH - 1)..end.min(old.len() - WIDTH + 1) {
            let run = &old[i..i + WIDTH];
            let Some(text) = phrase(before, run) else {
                continue;
            };
            if run.iter().any(|t| t.math)
                || text.contains(['\\', '$', '{', '}', '%'])
                || text.chars().filter(|c| c.is_alphanumeric()).take(5).count() < 5
            {
                continue;
            }
            claims.entry(text).or_insert_with(Claim::default);
            wanted.push((i, text));
        }
    }
    if claims.is_empty() {
        return;
    }
    for (at, run) in raw.windows(WIDTH).enumerate() {
        let token = run[0];
        if token.leaf != run[WIDTH - 1].leaf {
            continue;
        }
        let path = &leaves[token.leaf].path;
        let Some(text) = phrase(&files[path], run) else {
            continue;
        };
        let Some(claim) = claims.get_mut(text) else {
            continue;
        };
        let previous = raw[*claim.at.get_or_insert(at)];
        if previous.offset != token.offset
            || leaves[previous.leaf].path != *path
            || run.iter().any(|t| t.math)
        {
            claims.remove(text);
            continue;
        }
        claim.source += 1;
    }
    claims.retain(|_, claim| claim.source >= 2);
    if claims.is_empty() {
        return;
    }
    for run in old.windows(WIDTH) {
        if let Some(claim) = phrase(before, run).and_then(|text| claims.get_mut(text)) {
            claim.printed += 1;
        }
    }
    for (i, text) in wanted {
        let Some(claim) = claims.get(text) else {
            continue;
        };
        if claim.printed != claim.source {
            continue;
        }
        let Some(at) = claim.at else { continue };
        if !(0..WIDTH).all(|j| old[i + j].value == raw[at + j].value) {
            continue;
        }
        for j in 0..WIDTH {
            hits[i + j].get_or_insert(at + j);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{diff, source_tokens, tokens};
    use super::*;

    #[test]
    fn only_one_repeated_physical_range_can_supply_evidence() -> anyhow::Result<()> {
        let line = "同じ文章の中で何度も使う。";
        let files = BTreeMap::from([
            ("a.tex".into(), format!("{line}\n{line}")),
            ("b.tex".into(), line.to_string()),
        ]);
        let leaf = Leaf {
            path: "a.tex".into(),
            start: 0,
            end: line.len(),
        };
        let second = Leaf {
            path: "b.tex".into(),
            ..leaf.clone()
        };
        let shifted = Leaf {
            start: line.len() + 1,
            end: 2 * line.len() + 1,
            ..leaf.clone()
        };
        let linked = |leaves: &[Leaf], copies: usize| -> anyhow::Result<bool> {
            let before = format!("{line}\n").repeat(copies);
            let after = before.replace("何度も", "何回も");
            let old = tokens(&before, false)?;
            let changes: Vec<_> = diff(&old, &tokens(&after, false)?)?
                .into_iter()
                .filter(|op| op.tag() != similar::DiffTag::Equal)
                .collect();
            let (raw, _) = source_tokens(&files, leaves)?;
            let mut hits = vec![None; old.len()];
            fill(&before, &old, &changes, &raw, &files, leaves, &mut hits);
            Ok(hits.iter().any(Option::is_some))
        };
        let twice = [leaf.clone(), leaf.clone()];
        assert!(linked(&twice, 2)?);
        assert!(!linked(&twice, 1)?);
        assert!(!linked(&twice, 3)?);
        assert!(!linked(&[leaf.clone(), leaf.clone(), second], 3)?);
        assert!(!linked(&[leaf.clone(), leaf, shifted], 3)?);
        Ok(())
    }
}
