//! A single call such as \R can correspond to several printed tokens.
//! Authorize only known calls in a freshly imported document. We still
//! re-import the entire result and compare the structured output.
use super::{part, Correspondence, DiffOp, DiffTag, Patch};
use serde_json::Value;
use std::collections::BTreeSet;

/// Map the ink of a macro expansion back to the call itself. These anchors
/// have different lengths on the two sides, unlike literal text runs.
pub(super) fn anchors(
    notation: &fuzukue_v3::math::Notation,
    report: &Value,
    leaves: &[super::Leaf],
    input: &[super::Token<'_>],
    output: &[super::Token<'_>],
    pairs: &[(usize, usize)],
) -> super::Spans {
    let mut calls = super::Spans::new();
    let usage = report["math"]["formulas"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|formula| formula["uses"].as_array().into_iter().flatten());
    for row in usage {
        let pos = |key: &str| notation.lowered(row[key].as_u64()?.try_into().ok()?);
        let (Some(name), Some(start), Some(end)) =
            (row["name"].as_str(), pos("yu_start"), pos("yu_end"))
        else {
            continue;
        };
        if start >= end || notation.text.get(start..end).is_none() {
            continue;
        }
        let i = pairs.partition_point(|&(_, d)| output[d].end() <= start);
        let j = pairs.partition_point(|&(_, d)| output[d].offset < end);
        // Both flanks must be identified. Never point at a definition in
        // the preamble or guess between indistinguishable calls.
        if i == 0 || j == pairs.len() {
            continue;
        }
        let (first, last) = (pairs[i - 1].0 + 1, pairs[j].0);
        if first >= last || last - first > 128 {
            continue;
        }
        let mut matches = input[first..last]
            .iter()
            .filter(|tok| tok.value.strip_prefix('\\') == Some(name));
        let (Some(token), None) = (matches.next(), matches.next()) else {
            continue;
        };
        if token.leaf != input[first - 1].leaf || token.leaf != input[last].leaf {
            continue;
        }
        calls
            .entry(leaves[token.leaf].path.clone())
            .or_default()
            .push([token.offset, token.end(), start, end]);
    }
    calls
}

pub(super) struct Expansions<'a> {
    names: BTreeSet<&'a str>,
    unchanged: Vec<Option<usize>>,
}

impl<'a> Expansions<'a> {
    pub(super) fn new(ops: &[DiffOp], size: usize, map: &'a Value) -> Self {
        let names = map["math"]["formulas"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|m| m["uses"].as_array().into_iter().flatten())
            .filter_map(|row| row["name"].as_str())
            .collect();
        let mut unchanged = vec![None; size];
        for op in ops {
            if op.tag() == DiffTag::Equal {
                for (i, j) in op.old_range().zip(op.new_range()) {
                    unchanged[i] = Some(j);
                }
            }
        }
        Self { names, unchanged }
    }

    pub(super) fn edit(&self, view: &Correspondence<'_>, edit: DiffOp) -> Option<Patch> {
        if self.names.is_empty() {
            return None;
        }
        let span = edit.old_range();
        // Find neighbours shared by all three streams: the original TeX
        // and the two versions of the structured LaTeX export.
        let pair = |i: usize| Some((view.hits[i]?, self.unchanged[i]?));
        let (left, before) = (0..span.start).rev().take(128).find_map(pair)?;
        let (right, after) = (span.end..view.hits.len()).take(128).find_map(pair)?;
        let [token] = view.raw.get(left + 1..right)? else {
            return None;
        };
        let name = token.value.strip_prefix('\\')?;
        if !self.names.contains(name)
            || view.raw[left].leaf != token.leaf
            || view.raw[right].leaf != token.leaf
        {
            return None;
        }
        let path = &view.leaves[token.leaf].path;
        let file = &view.files[path];
        // Do not rename a command declaration if it happens to match.
        if matches!(
            view.raw[left].value,
            r"\def" | r"\let" | r"\gdef" | r"\newcommand" | r"\renewcommand"
        ) || view.raw[left].value == "{"
            && left > 0
            && matches!(
                view.raw[left - 1].value,
                r"\newcommand" | r"\renewcommand" | r"\providecommand" | r"\DeclareMathOperator"
            )
        {
            return None;
        }
        let text = part(view.target, &view.new, before + 1..after);
        if text.contains(['\n', '\r', '%', '$']) || text.len() > 4096 {
            return None;
        }
        // A renamed control word cannot absorb a following letter.
        if file[token.end()..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            return None;
        }
        Some(Patch {
            path: path.clone(),
            start: token.offset,
            end: token.end(),
            text: text.to_owned(),
        })
    }
}
