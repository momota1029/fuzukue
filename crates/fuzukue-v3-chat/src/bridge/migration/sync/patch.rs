//! Project only changes to an existing TeX file. The unchanged parts of
//! the source, including comments, macro spellings, package options and
//! whitespace, never pass through a TeX printer.
use super::super::book::Leaf;
mod align;
mod ams;
pub(super) mod beamer;
pub(super) mod columns;
mod commands;
mod credits;
pub(super) mod definitions;
mod formula;
mod heading_names;
mod lists;
mod math_links;
mod nodes;
mod plots;
mod references;
mod repeated;
use anyhow::{bail, ensure, Context, Result};
use similar::{capture_diff_slices_deadline, Algorithm, DiffOp, DiffTag};
use std::{
    collections::BTreeMap,
    ops::Range,
    time::{Duration, Instant},
};

// Bound all token buffers even when a generated file is a single run of
// punctuation. A large book may contain over 800k short Japanese/math tokens.
const MAX_TOKENS: usize = 1_200_000;
const SHORT_DOCUMENT: usize = 16_384;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(super) struct Patch {
    pub path: String,
    pub start: usize,
    pub end: usize,
    pub text: String,
}

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    value: &'a str,
    offset: usize,
    leaf: usize,
    math: bool,
}
impl Token<'_> {
    fn end(self) -> usize {
        self.offset + self.value.len()
    }
}

// TeX consumes two individual unbraced tokens in \frac12 and \binom nk.
// Keep their source ranges separate while still treating a normal page
// number, year, or grouped numerator as a single editable token.
fn compact_argument(before: &[Token<'_>], leaf: usize) -> bool {
    let command = |token: &Token<'_>| {
        token.leaf == leaf
            && matches!(
                token.value,
                r"\frac" | r"\dfrac" | r"\tfrac" | r"\binom" | r"\tbinom" | r"\dbinom"
            )
    };
    match before {
        [.., op] if command(op) => true,
        [.., op, arg] if command(op) && arg.leaf == leaf => {
            arg.value.len() == 1 && arg.value.as_bytes()[0].is_ascii_alphanumeric()
        }
        _ => false,
    }
}

// The key and toc flag precede the printed title in Yumark. Matching them
// to a trailing TeX \label or \addcontentsline would jump past the title.
// Keep the whole prefix as a token: a change in it still needs a structured
// export. A separately editable toc_title is not metadata.
fn heading_prefix<'a>(name: &str, tail: &'a str) -> Option<&'a str> {
    if !matches!(
        name,
        r"\part"
            | r"\chapter"
            | r"\section"
            | r"\subsection"
            | r"\subsubsection"
            | r"\paragraph"
            | r"\subparagraph"
    ) {
        return None;
    }
    let options = tail.strip_prefix("_title(")?;
    let (args, _) = options[..options.floor_char_boundary(1024)]
        .lines()
        .next()?
        .split_once(")[")?;
    args.split(',')
        .all(|arg| {
            let arg = arg.trim();
            matches!(arg, "toc=true" | "numbered=false")
                || arg.starts_with("ref=\"") && arg.ends_with('"')
        })
        .then(|| &options[args.len() + 1..])
}

fn lex<'a>(
    s: &'a str,
    base: usize,
    leaf: usize,
    tex: bool,
    out: &mut Vec<Token<'a>>,
) -> Result<()> {
    let mut tail = s;
    let mut math = false;
    while let Some(c) = tail.chars().next() {
        let begin = s.len() - tail.len();
        if c.is_whitespace() {
            tail = tail.trim_start();
            continue;
        }
        if tex && c == '%' {
            tail = tail.split_once('\n').map_or("", |(_, rest)| rest);
            continue;
        }
        if !tex
            && tail.starts_with("//")
            && (begin == 0 || s[..begin].ends_with(char::is_whitespace))
        {
            tail = tail.split_once('\n').map_or("", |(_, rest)| rest);
            continue;
        }
        tail = &tail[c.len_utf8()..];
        let alphabet = |x: char| x.is_ascii_alphabetic() || x == '@';
        if !tex
            && c == '#'
            && !math
            && (begin == 0 || s[..begin].ends_with('\n'))
            && tail.trim_start_matches('#').starts_with(':')
        {
            // A Yumark heading carries the key before the title. The TeX
            // label follows it. Don't align the key across the heading.
            tail = tail.trim_start_matches(|ch: char| !ch.is_whitespace());
        } else if c == '$' {
            if let Some(rest) = tail.strip_prefix('$') {
                tail = rest;
            }
            math = !math;
        } else if c == '\\' {
            if tail.starts_with(alphabet) {
                tail = tail.trim_start_matches(alphabet);
                let name = &s[begin..s.len() - tail.len()];
                if tex && name == r"\setlist" {
                    // A default can happen to affect just one list today.
                    // Keep its numbers out of prose matching so the list
                    // projector writes local overrides for this edit.
                    tail = lists::after_defaults(tail).unwrap_or(tail);
                } else if !tex && !math && tail.starts_with("_title(") {
                    tail = heading_prefix(name, tail).unwrap_or(tail);
                }
            } else if let Some(sym) = tail.chars().next() {
                tail = &tail[sym.len_utf8()..];
            }
        } else if tex && c.is_ascii_alphanumeric() && compact_argument(out, leaf) {
            // The single character has already been consumed.
        } else if c.is_ascii_alphabetic() {
            tail = tail.trim_start_matches(|v: char| v.is_ascii_alphabetic());
        } else if c.is_ascii_digit() {
            tail = tail.trim_start_matches(|v: char| v.is_ascii_digit());
        }
        ensure!(
            out.len() < MAX_TOKENS,
            "同期対象の語数が多すぎます。章ごとに同期してください"
        );
        let value = &s[begin..s.len() - tail.len()];
        out.push(Token {
            value,
            offset: base + begin,
            leaf,
            math,
        });
    }
    Ok(())
}

fn tokens(s: &str, tex: bool) -> Result<Vec<Token<'_>>> {
    let mut result = Vec::new();
    lex(s, 0, 0, tex, &mut result)?;
    Ok(result)
}

fn diff(old: &[Token<'_>], new: &[Token<'_>]) -> Result<Vec<DiffOp>> {
    let a: Vec<_> = old.iter().map(|t| t.value).collect();
    let b: Vec<_> = new.iter().map(|t| t.value).collect();
    let until = Instant::now() + Duration::from_secs(3);
    // For a long draft this is only used between two edits of the same
    // document. Myers skips the common prefix and suffix before searching.
    let algorithm = if a.len().max(b.len()) > SHORT_DOCUMENT {
        Algorithm::Myers
    } else {
        Algorithm::Patience
    };
    let ops = capture_diff_slices_deadline(algorithm, &a, &b, Some(until));
    ensure!(
        Instant::now() < until,
        "対応する語を特定できませんでした。変更量を小さくしてください"
    );
    Ok(ops)
}

fn aligned(old: &[Token<'_>], raw: &[Token<'_>], tex: bool) -> Result<Vec<Option<usize>>> {
    let mut hits = vec![None; old.len()];
    let mut pairs = align::pairs(old, raw)?;
    if !tex {
        let mut pins = nodes::anchors(raw, old);
        for p in &mut pins {
            *p = (p.1, p.0);
        }
        nodes::fill(&mut pairs, pins);
    }
    for (left, right) in pairs {
        hits[left] = Some(right);
    }
    // Normalized key separators are only interchangeable *inside* a
    // matching label/ref command and between already aligned neighbours.
    let mut opened = None;
    for (i, group) in old.windows(3).enumerate() {
        match group[0].value {
            "{" => opened = Some(i),
            "}" => opened = None,
            _ => {}
        }
        if group[1].value != "_" || hits[i + 1].is_some() {
            continue;
        }
        let (Some(at), Some(end)) = (hits[i], hits[i + 2]) else {
            continue;
        };
        if end != at + 2 || raw[at + 1].value != ":" {
            continue;
        }
        let Some(brace) = opened else {
            continue;
        };
        if brace > 0
            && matches!(
                old[brace - 1].value,
                r"\label" | r"\ref" | r"\eqref" | r"\pageref" | r"\autoref" | r"\cref" | r"\Cref"
            )
            && hits[brace].is_some()
            && hits[brace - 1].is_some()
        {
            hits[i + 1] = Some(at + 1);
        }
    }
    Ok(hits)
}

fn part<'a>(src: &'a str, toks: &[Token<'_>], span: Range<usize>) -> &'a str {
    if span.is_empty() {
        ""
    } else {
        &src[toks[span.start].offset..toks[span.end - 1].end()]
    }
}

fn separator(text: &str, left: Option<Token<'_>>, right: Option<Token<'_>>) -> &'static str {
    match (left, right) {
        (Some(a), Some(b)) if a.leaf == b.leaf && a.end() < b.offset => {
            let gap = &text[a.end()..b.offset];
            if !gap.trim().is_empty() {
                ""
            } else if gap.matches('\n').count() >= 2 {
                "\n\n"
            } else if gap.contains('\n') {
                "\n"
            } else {
                " "
            }
        }
        _ => "",
    }
}

fn literal(text: &str) -> String {
    let mut s = String::new();
    for c in text.chars() {
        match c {
            // Preserve math tokens. An edit that needs different markup
            // will take the checked LaTeX path after round-trip validation.
            '%' | '#' | '&' => {
                s.push('\\');
                s.push(c);
            }
            '–' => s.push_str("--"),
            '—' => s.push_str("---"),
            '“' => s.push_str("``"),
            '”' => s.push_str("''"),
            '‘' => s.push_str(r"\textquoteleft{}"),
            '’' => s.push_str(r"\textquoteright{}"),
            _ => s.push(c),
        }
    }
    s
}

// TeX consumes the entire control word. Replacing '+' in 'x+y' with
// '\ast' must not produce the unrelated command '\asty'.
fn joins_control_word(left: &str, right: &str) -> bool {
    let letter = |c: char| c.is_ascii_alphabetic() || c == '@';
    if !right.starts_with(letter) {
        return false;
    }
    let head = left.trim_end_matches(letter);
    head.len() != left.len() && head.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1
}

struct Correspondence<'a> {
    new: Vec<Token<'a>>,
    raw: Vec<Token<'a>>,
    hits: Vec<Option<usize>>,
    files: &'a BTreeMap<String, String>,
    leaves: &'a [Leaf],
    boundaries: Boundaries,
    target: &'a str,
    tex: bool,
}

impl<'a> Correspondence<'a> {
    // For an insertion next to an entire command, the neighbour includes
    // its delimiters. A replacement still addresses the literal token.
    fn neighbour(&self, index: usize) -> Token<'a> {
        let mut t = self.raw[index];
        if let Some(span) = self.boundaries.get(&index) {
            t.offset = span.start;
            t.value = &self.files[&self.leaves[t.leaf].path][span.clone()];
        }
        t
    }

    fn locate(&self, change: DiffOp, original_gap: &str) -> Result<Patch> {
        let before = change.old_range();
        let after = change.new_range();
        let old_prev = before
            .start
            .checked_sub(1)
            .and_then(|i| self.hits[i])
            .map(|i| self.neighbour(i));
        let old_next = self
            .hits
            .get(before.end)
            .copied()
            .flatten()
            .map(|i| self.neighbour(i));
        let next = |i: usize| self.new.get(i).copied();
        let prev = |i: usize| i.checked_sub(1).and_then(next);
        let input = part(self.target, &self.new, after.clone());
        ensure!(!input.contains('\0'), "無効な文字が含まれています");
        if !self.tex {
            // Check the source of the edit. Only literal() may introduce
            // TeX controls here, including explicit opening/closing quotes.
            ensure!(
                !input.contains('\\'),
                "Yumark のコマンドには構造変換が必要です"
            );
            // Never insert an unprinted Yumark math word (e.g. dot, cal,
            // subset) as LaTeX letters. Keep simple number corrections local.
            let in_math = prev(after.start).is_some_and(|t| t.math);
            ensure!(
                !input.contains('$') && (!in_math || input.chars().all(|c| c.is_ascii_digit())),
                "数式の構造変換が必要です"
            );
        }
        let mut text = if self.tex {
            input.to_owned()
        } else {
            literal(input)
        };
        let (leaf, mut start, mut end) = if !before.is_empty() {
            let first = self.hits[before.start].context("TeX の変更元が不明です")?;
            let last = first + before.len() - 1;
            ensure!(
                self.hits[before.clone()]
                    .iter()
                    .copied()
                    .eq((first..=last).map(Some)),
                "TeX の変更範囲が連続していません"
            );
            let a = self.raw[first];
            let b = self.raw[last];
            ensure!(a.leaf == b.leaf, "変更が複数の原本にまたがっています");
            if first == last
                && a.value.len() == 1
                && a.value.as_bytes()[0].is_ascii_alphanumeric()
                && compact_argument(&self.raw[..first], a.leaf)
                && text.chars().nth(1).is_some()
            {
                text = format!("{{{text}}}");
            }
            let file = &self.files[&self.leaves[a.leaf].path];
            for pair in self.raw[first..=last].windows(2) {
                let gap = &file[pair[0].end()..pair[1].offset];
                ensure!(gap.trim().is_empty(), "変更範囲に TeX のコメントがあります");
            }
            // A space terminating a control word is consumed by TeX.
            // When a control symbol takes its place (\lVert A becomes
            // \left\|A), remove that one separator only if the export
            // joins the symbol to the very same next token.
            let remove_separator = self.tex
                && !after.is_empty()
                && old_next.zip(next(after.end)).is_some_and(|(old, new)| {
                    let last = self.new[after.end - 1];
                    // For compact x\mid P, the space serves only to
                    // terminate \mid. In x \mid P keep both gaps.
                    let compact_middle = b.value == r"\mid"
                        && input == r"\middle|"
                        && !file[..b.offset].ends_with(char::is_whitespace);
                    old.leaf == b.leaf
                        && old.value == new.value
                        && file.get(b.end()..old.offset) == Some(" ")
                        && joins_control_word(b.value, old.value)
                        && (compact_middle
                            || last.end() == new.offset
                                && last.value.starts_with('\\')
                                && !joins_control_word(last.value, new.value))
                });
            (a.leaf, a.offset, b.end() + usize::from(remove_separator))
        } else {
            // Use a neighbouring token in the same text run. Do not cross
            // a label argument, comment, environment delimiter or input.
            let left = separator(self.target, prev(after.start), next(after.start));
            let right = separator(self.target, prev(after.end), next(after.end));
            let prev_space = !left.is_empty();
            let next_space = !right.is_empty();
            // When wrapping existing words, keep the original separator
            // outside the group. Two adjacent groups can share a single
            // insertion at the boundary: "a b" -> "a} \textbf{b".
            if self.tex {
                if let (Some(a), Some(b)) = (old_prev, old_next) {
                    if let Some(patch) = self.wrap_gap(a, b, input, left, right) {
                        return Ok(patch);
                    }
                }
            }
            let use_right = match (old_prev, old_next) {
                (None, None) => bail!("TeX の挿入位置が不明です"),
                (None, _) => true,
                (_, None) => false,
                (Some(a), Some(b)) => {
                    let gap = (a.leaf == b.leaf && a.end() <= b.offset)
                        .then(|| &self.files[&self.leaves[a.leaf].path][a.end()..b.offset])
                        .filter(|s| s.trim().is_empty());
                    let neighbours = gap.is_some();
                    if self.tex
                        && neighbours
                        && input == r"\right"
                        && right.is_empty()
                        && matches!(
                            b.value,
                            r"\}" | ")" | "]" | "|" | r"\|" | r"\rangle" | r"\rfloor" | r"\rceil"
                        )
                    {
                        // Prefix the original closing delimiter directly.
                        // Preserve the author's gap before it, even at a
                        // line break or when there was no gap at all.
                        true
                    } else if self.tex
                        && b.value == r"\maketitle"
                        && input.starts_with(r"\begin{abstract}")
                    {
                        // In AMS output the authors may follow \begin{document}
                        // even when the original declares them in the preamble.
                        true
                    } else if original_gap.contains('\n')
                        && (left == original_gap) != (right == original_gap)
                    {
                        // A pre-existing paragraph break belongs to the source.
                        // At the start of a paragraph attach the insertion to
                        // its first word, never to the preceding chapter title.
                        left == original_gap
                    } else if !self.tex
                        && !a.math
                        && !b.math
                        && left.is_empty()
                        && right.is_empty()
                        && gap.is_some_and(|s| s.contains('\n'))
                    {
                        // A Japanese soft wrap can disappear in Yumark. Keep
                        // the original line ending and indentation in TeX.
                        true
                    } else if !self.tex
                        && neighbours
                        && a.end() < b.offset
                        && prev_space != next_space
                    {
                        // Keep the existing white space outside the new
                        // punctuation. “word” starts at the right token,
                        // its closing mark belongs to the left one.
                        prev_space
                    } else if left.contains('\n') != right.contains('\n') {
                        right.contains('\n')
                    } else {
                        neighbours
                            && next_space
                            && !matches!(b.value, "}" | "]" | "$" | "." | "," | "。" | "、")
                            || !neighbours && !prev_space && next_space
                    }
                }
            };
            if use_right {
                let b = old_next.context("挿入位置が見つかりません")?;
                if right != " "
                    || !self.tex
                    || (b.value == "$" && b.math)
                    || !matches!(b.value, "$" | "}" | "=" | "+" | "-" | "," | ".")
                {
                    text.push_str(right);
                }
                (b.leaf, b.offset, b.offset)
            } else {
                let a = old_prev.context("挿入位置が見つかりません")?;
                if left != " "
                    || !self.tex
                    || (a.value == "$" && !a.math)
                    || !matches!(a.value, "$" | "{" | "=" | "+" | "-")
                {
                    text.insert_str(0, left);
                }
                (a.leaf, a.end(), a.end())
            }
        };
        let file = &self.leaves[leaf];
        let src = &self.files[&file.path];
        // Remove at most one separator, respecting source line breaks.
        if text.is_empty() && !before.is_empty() {
            // When a deletion joins two neighbours (e.g. 「A 語」→「A」),
            // the single space attached to the deleted words goes with
            // them. Use the requested adjacency, independent of the script
            // or punctuation. Keep comments, indentation and TeX gaps.
            let joined = prev(after.start)
                .zip(next(after.end))
                .is_some_and(|(a, b)| !a.math && !b.math && a.end() == b.offset);
            if let Some((a, b)) = old_prev.zip(old_next).filter(|(a, b)| {
                joined
                    && a.leaf == leaf
                    && b.leaf == leaf
                    && !a.math
                    && !b.math
                    && matches!(
                        (src.get(a.end()..start), src.get(end..b.offset)),
                        (Some(" "), Some("")) | (Some(""), Some(" "))
                    )
            }) {
                start = a.end();
                end = b.offset;
            } else if src[end..file.end].starts_with(' ')
                && (src[file.start..start].ends_with(char::is_whitespace)
                    || start == file.start
                    || src[file.start..start].ends_with('{'))
            {
                end += 1;
            } else if src[file.start..start].ends_with(' ')
                && src[end..file.end].starts_with(['.', ',', '。', '、', '}'])
            {
                start -= 1;
            }
        }
        let right = &src[end..];
        if joins_control_word(&src[..start], if text.is_empty() { right } else { &text }) {
            text.insert(0, ' ');
        }
        if joins_control_word(&text, right) {
            text.push(' ');
        }
        if src.contains("\r\n") {
            text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        Ok(Patch {
            path: file.path.clone(),
            start,
            end,
            text,
        })
    }

    fn wrap_gap(
        &self,
        a: Token<'_>,
        b: Token<'_>,
        input: &str,
        left: &str,
        right: &str,
    ) -> Option<Patch> {
        if a.math || b.math || a.leaf != b.leaf || a.end() >= b.offset || input.contains('\n') {
            return None;
        }
        let path = &self.leaves[a.leaf].path;
        let gap = &self.files[path][a.end()..b.offset];
        if !gap.trim().is_empty() || gap.matches('\n').count() >= 2 {
            return None;
        }
        let (start, end, text) = match (left, right) {
            (" ", "") if input.ends_with('{') => (b.offset, b.offset, input.to_owned()),
            ("", " ") if input.starts_with('}') => (a.end(), a.end(), input.to_owned()),
            ("", "") if input.starts_with('}') && input.ends_with('{') => {
                let (end, start) = input.split_once(' ')?;
                if !end.ends_with('}') || !start.starts_with('\\') {
                    return None;
                }
                (a.end(), b.offset, format!("{end}{gap}{start}"))
            }
            _ => return None,
        };
        Some(Patch {
            path: path.clone(),
            start,
            end,
            text,
        })
    }
}

// A listed title is editable once in Yumark. Only mirror a change inside
// the two literal, equal arguments recognized by the importer. In particular,
// \markboth and identical prose are independent, even on the very same line.
fn repeat_heading_edits(
    patches: &mut Vec<Patch>,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    raw: &[Token<'_>],
) {
    use super::super::syntax::{group, heading_metadata};
    let mut pairs = BTreeMap::new();
    for token in raw {
        let Some(command @ ("part" | "chapter" | "section" | "subsection" | "subsubsection")) =
            token.value.strip_prefix('\\')
        else {
            continue;
        };
        let leaf = &leaves[token.leaf];
        let file = &files[&leaf.path];
        let end = file.floor_char_boundary(leaf.end.min(token.end() + 16384));
        let Some((name, rest)) = file[token.end()..end].strip_prefix('*').and_then(group) else {
            continue;
        };
        let Some((heading, entry)) = heading_metadata(rest).matching_titles(command, name) else {
            continue;
        };
        // Both are subslices of the same bounded TeX leaf. Keep UTF-8 byte
        // offsets, including when a label sits inside the first argument.
        let offset = |s: &str| s.as_ptr().addr() - file.as_ptr().addr();
        let (a, b) = (offset(heading), offset(entry));
        for (from, to) in [(a, b), (b, a)] {
            pairs.insert((leaf.path.as_str(), from), (from + heading.len(), to));
        }
    }
    for i in 0..patches.len() {
        let edit = &patches[i];
        let key = (edit.path.as_str(), edit.start);
        if let Some((&(path, start), &(end, other))) = pairs.range(..=key).next_back() {
            if path == edit.path && edit.end <= end {
                patches.push(Patch {
                    start: other + (edit.start - start),
                    end: other + (edit.end - start),
                    ..edit.clone()
                });
            }
        }
    }
}

// The standalone printer supplies an extra plain-text copy of a heading
// formula for hyperref. Only the visible argument belongs in a patch.
// Drop the wrapper before tokenizing so an edit spanning two formulas
// cannot copy a fragment of a generated PDF string into the original.
fn printed_body(input: &str) -> std::borrow::Cow<'_, str> {
    use super::super::syntax::group;
    const NAME: &str = r"\texorpdfstring";
    let mut out = String::new();
    let mut start = 0;
    for (at, _) in input.match_indices(NAME) {
        if at < start {
            continue;
        }
        let tail = &input[at + NAME.len()..];
        if !tail.starts_with("{$ ") && !tail.starts_with(r"{\ensuremath{") {
            continue;
        }
        let tail = &tail[..tail.floor_char_boundary(16384)];
        let Some((body, rest)) = group(tail) else {
            continue;
        };
        let Some((_, next)) = group(rest) else {
            continue;
        };
        if body.ends_with(" $") || body.starts_with(r"\ensuremath{") {
            out.push_str(&input[start..at]);
            out.push_str(body);
            start = at + NAME.len() + tail.len() - next.len();
        }
    }
    if start == 0 {
        return input.into();
    }
    out.push_str(&input[start..]);
    out.into()
}

pub(super) fn transfer(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    tex: bool,
    map: &serde_json::Value,
) -> Result<Vec<Patch>> {
    let mut patches = vec![];
    let mut remaining = std::borrow::Cow::Borrowed(after);
    if tex {
        if let Some(entry) = map["sync"]["entry"].as_str() {
            for project in [ams::project, heading_names::project, lists::project] {
                if let Some((text, edits)) = project(before, &remaining, files, leaves, entry) {
                    remaining = std::borrow::Cow::Owned(text);
                    patches.extend(edits);
                }
            }
        }
    } else {
        if let Some(entry) = map["sync"]["entry"].as_str() {
            if let Some((text, edits)) = beamer::project(before, &remaining, files, leaves, entry) {
                remaining = std::borrow::Cow::Owned(text);
                patches.extend(edits);
            }
        }
        for project in [math_links::project, references::project] {
            if let Some((text, edits)) = project(before, &remaining, files, leaves, map) {
                remaining = std::borrow::Cow::Owned(text);
                patches.extend(edits);
            }
        }
        for project in [
            columns::project,
            columns::alignment::project,
            plots::project,
        ] {
            if let Some((text, edits)) = project(before, &remaining, files, leaves) {
                remaining = std::borrow::Cow::Owned(text);
                patches.extend(edits);
            }
        }
    }
    if before != remaining {
        patches.extend(text_edits(before, &remaining, files, leaves, tex, map)?);
    }
    patches.sort_by(|a, b| (&a.path, a.start, a.end).cmp(&(&b.path, b.start, b.end)));
    patches.dedup();
    ensure!(patches.windows(2).all(|v| v[0].path!=v[1].path || (v[0].end<=v[1].start && v[0].start!=v[1].start)),
        "同じ原本範囲に異なる変更が重なっています");
    Ok(patches)
}

fn text_edits(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    tex: bool,
    map: &serde_json::Value,
) -> Result<Vec<Patch>> {
    // Both the inline projection and the structured TeX fallback can
    // supply the edit. The latter can supply *both* copies; dedup below.
    let listed = if tex {
        files.values().any(|s| s.contains(r"\addcontentsline"))
    } else {
        before.contains("toc=true")
    };
    if !tex {
        if let Some(edit) = formula::variable(before, after, files, leaves, map) {
            let mut patches = vec![edit];
            if listed {
                let (raw, _) = source_tokens(files, leaves)?;
                repeat_heading_edits(&mut patches, files, leaves, &raw);
                patches.sort_by_key(|p| p.start);
            }
            return Ok(patches);
        }
    }
    let document = before;
    let mut header = None;
    let printed;
    let (before, after) = if tex {
        printed = (printed_body(before), printed_body(after));
        (printed.0.as_ref(), printed.1.as_ref())
    } else {
        let (head, a) = before
            .split_once("\n...\n")
            .context("Yumark の本文が見つかりません")?;
        let (other, b) = after
            .split_once("\n...\n")
            .context("Yumark の本文が見つかりません")?;
        header = (head != other).then_some((head, other));
        (a, b)
    };
    let old = tokens(before, tex)?;
    let new = tokens(after, tex)?;
    let ops = diff(&old, &new)?;
    let changes: Vec<_> = ops
        .iter()
        .copied()
        .filter(|op| op.tag() != DiffTag::Equal)
        .collect();
    ensure!(changes.len() <= 2048, "一度に同期する差分が多すぎます");
    let (raw, boundaries) = source_tokens(files, leaves)?;
    if !tex && header.is_none() && changes.len() > 1 {
        if let Some(patch) = definitions::repeated_text(before, after, files, leaves, &raw) {
            return Ok(vec![patch]);
        }
    }
    let mut hits = aligned(&old, &raw, tex)?;
    if tex {
        if let Some(entry) = map["sync"]["entry"].as_str() {
            credits::fill(before, &old, &raw, files, leaves, entry, &mut hits);
        }
    } else {
        repeated::fill(before, &old, &changes, &raw, files, leaves, &mut hits);
    }
    let reverse = Correspondence {
        boundaries,
        new,
        raw,
        hits,
        files,
        leaves,
        target: after,
        tex,
    };
    let mut macros = None;
    let mut patches = if let Some((head, other)) = header {
        definitions::edits(head, other, map, files, leaves, &reverse.raw)?
    } else {
        Vec::with_capacity(changes.len())
    };
    for op in changes {
        if tex {
            if let Some(patch) = formula::operand_gap(&old, &reverse, op)
                .or_else(|| beamer::item_pause(&old, &reverse, op))
            {
                patches.push(patch);
                continue;
            }
        }
        let at = op.old_range().start;
        let gap = separator(
            before,
            at.checked_sub(1).map(|i| old[i]),
            old.get(at).copied(),
        );
        match reverse.locate(op, gap) {
            Ok(patch) => patches.push(patch),
            Err(error) if tex => {
                let spans =
                    macros.get_or_insert_with(|| commands::Expansions::new(&ops, old.len(), map));
                let patch = spans.edit(&reverse, op).ok_or(error)?;
                patches.push(patch);
            }
            Err(error) => {
                let start = document.len() - before.len();
                let patch =
                    formula::in_diff(document, start, &old, &reverse, op, map).ok_or(error)?;
                patches.push(patch);
            }
        }
    }
    if listed {
        repeat_heading_edits(&mut patches, files, leaves, &reverse.raw);
    }
    Ok(patches)
}

type Boundaries = BTreeMap<usize, Range<usize>>;

// A PDF bookmark can repeat words and numbers from the visible argument.
// Exclude it from matching and remember the outer edges of the command.
// "The \texorpdfstring{$N=1$}{N=1} case" must accept "new case"
// *after* both arguments. Otherwise the PDF outline silently loses "new".
fn bookmarks(
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    tokens: &mut Vec<Token<'_>>,
) -> Boundaries {
    use super::super::syntax::group;
    let mut edges = Boundaries::new();
    let Some(mut i) = tokens.iter().position(|t| t.value == r"\texorpdfstring") else {
        return edges;
    };
    let mut written = i;
    while i < tokens.len() {
        let t = tokens[i];
        if t.value == r"\texorpdfstring" {
            let leaf = &leaves[t.leaf];
            let file = &files[&leaf.path];
            let limit = file.floor_char_boundary(leaf.end.min(t.end() + 16384));
            let tail = &file[t.end()..limit];
            if let Some((body, rest)) = group(tail) {
                if let Some((_, next)) = group(rest) {
                    let end = limit - rest.len() - 1;
                    let stop = limit - next.len();
                    let at = |pos| {
                        i + tokens[i..].partition_point(|v| v.leaf == t.leaf && v.offset < pos)
                    };
                    let (a, b, c) = (at(end - body.len()), at(end), at(stop));
                    if a < b {
                        let first = written;
                        tokens.copy_within(a..b, written);
                        written += b - a;
                        edges.insert(first, t.offset..tokens[first].end());
                        edges
                            .entry(written - 1)
                            .or_insert(tokens[written - 1].offset..stop)
                            .end = stop;
                    }
                    i = c;
                    continue;
                }
            }
        }
        tokens[written] = t;
        i += 1;
        written += 1;
    }
    tokens.truncate(written);
    edges
}

fn source_tokens<'a>(
    files: &'a BTreeMap<String, String>,
    leaves: &[Leaf],
) -> Result<(Vec<Token<'a>>, Boundaries)> {
    let mut raw = Vec::new();
    for (i, leaf) in leaves.iter().enumerate() {
        let section = files
            .get(&leaf.path)
            .and_then(|s| s.get(leaf.start..leaf.end))
            .context("原本の範囲を読み取れません")?;
        lex(section, leaf.start, i, true, &mut raw)?;
    }
    let edges = bookmarks(files, leaves, &mut raw);
    Ok((raw, edges))
}

pub(super) type Spans = BTreeMap<String, Vec<[usize; 4]>>;

#[test]
fn listed_heading_wins_over_running_head_and_label() -> Result<()> {
    let text = r"\documentclass{jsarticle}
\begin{document}
\tableofcontents
\section*{前書きと番号対応}
\phantomsection% 前書きと番号対応
\addcontentsline{toc}{section}{前書きと番号対応}
\markboth{前書きと番号対応}{前書きと番号対応}\label{preface}
本文中の前書きと番号対応。
\section{Introduction}
\subsection*{A map $f$}\label{detail}
\addcontentsline{toc}{subsection}{A map $f$}
Body.
\end{document}";
    let before = r#"header
...


\contents(depth=2)()

\section_title(toc=true, ref="sec_preface")[前書きと番号対応]

本文中の前書きと番号対応。

# Introduction

\subsection_title(toc=true, ref="sec_detail")[A map $ f $]

Body.
"#;
    let after = before.replace("[前書きと番号対応]", "[前書きと節番号]");
    let files = BTreeMap::from([("paper.tex".into(), text.to_owned())]);
    let leaves = [Leaf {
        path: "paper.tex".into(),
        start: 0,
        end: text.len(),
    }];
    let edits = transfer(
        before,
        &after,
        &files,
        &leaves,
        false,
        &serde_json::Value::Null,
    )?;
    let mut changed = text.to_owned();
    for e in edits.iter().rev() {
        changed.replace_range(e.start..e.end, &e.text);
    }
    assert_eq!(
        changed,
        text.replace(r"\section*{前書きと番号対応}", r"\section*{前書きと節番号}")
            .replace("{section}{前書きと番号対応}", "{section}{前書きと節番号}")
    );
    Ok(())
}

#[test]
fn repeated_heading_edits_stay_within_the_same_literal_pair() -> Result<()> {
    let text = r"\chapter*{\label{p}  前書き $x$ }\phantomsection% 前書き $x$
\addcontentsline{toc}{chapter}{ 前書き $x$  }\markboth{前書き $x$}{}
\section*{前書き $x$}\addcontentsline{toc}{section}{Short}
\section*{前書き $x$}\addcontentsline{lof}{section}{前書き $x$}
\section*{前書き $x$}\addcontentsline{toc}{chapter}{前書き $x$}
\section*{前書き $x$}Body.\addcontentsline{toc}{section}{前書き $x$}";
    let files = BTreeMap::from([("book.tex".into(), text.to_owned())]);
    let leaves = [Leaf {
        path: "book.tex".into(),
        start: 0,
        end: text.len(),
    }];
    let (tokens, _) = source_tokens(&files, &leaves)?;
    let offsets: Vec<_> = text.match_indices("$x$").map(|(i, _)| i + 1).collect();
    for (index, &start) in offsets.iter().enumerate() {
        let mut edits = vec![Patch {
            path: "book.tex".into(),
            start,
            end: start + 1,
            text: "z".into(),
        }];
        repeat_heading_edits(&mut edits, &files, &leaves, &tokens);
        if index == 0 || index == 2 {
            assert_eq!(edits.len(), 2);
            assert_eq!(edits[1].start, offsets[2 - index]);
            assert_eq!(edits[1].end, offsets[2 - index] + 1);
        } else {
            assert_eq!(edits.len(), 1);
        }
    }
    Ok(())
}

#[test]
fn edits_next_to_pdf_strings_stay_outside_both_arguments() -> Result<()> {
    for (source, before, after, expected) in [
        (
            r"\section{A map $f$ and $x_i$}",
            r"\section{A map \texorpdfstring{$ f $}{f} and \texorpdfstring{$ x_{i} $}{x\_i}}",
            r"\section{A map \texorpdfstring{$ g $}{g} and \texorpdfstring{$ x_{i} $}{x\_i}}",
            r"\section{A map $g$ and $x_i$}",
        ),
        (
            r"\section{A map \texorpdfstring{$f$}{custom name}}",
            r"\section{A map \texorpdfstring{$ f $}{f}}",
            r"\section{A map \texorpdfstring{$ g $}{g}}",
            r"\section{A map \texorpdfstring{$g$}{custom name}}",
        ),
        (
            r"\section{The \texorpdfstring{$N=1$}{N=1} case}",
            "The $N=1$ case",
            "The $N=1$ revised case",
            r"\section{The \texorpdfstring{$N=1$}{N=1} revised case}",
        ),
        (
            r"\section{\texorpdfstring{測}{測}定}",
            "測定",
            "再測定",
            r"\section{再\texorpdfstring{測}{測}定}",
        ),
        (
            r"\section{The \texorpdfstring{word}{word}}",
            "The word",
            "The word again",
            r"\section{The \texorpdfstring{word}{word} again}",
        ),
        (
            r"Use \texorpdfstring{$x_{ij}$}{{old} label}.",
            "Use $x_{ij}$.",
            "Use $x_{ij}$ here.",
            r"Use \texorpdfstring{$x_{ij}$}{{old} label} here.",
        ),
    ] {
        let files = BTreeMap::from([("main.tex".into(), source.to_owned())]);
        let leaves = [Leaf {
            path: "main.tex".into(),
            start: 0,
            end: source.len(),
        }];
        let mut target = source.to_owned();
        for patch in transfer(
            before,
            after,
            &files,
            &leaves,
            true,
            &serde_json::Value::Null,
        )?
        .into_iter()
        .rev()
        {
            target.replace_range(patch.start..patch.end, &patch.text);
        }
        assert_eq!(target, expected);
    }
    Ok(())
}

#[test]
fn fractional_locator_edits_preserve_original_delimiters_and_group_multiple_digits() -> Result<()> {
    let text = r"See \cite[Section~3\(\frac12\).20, pp.~143--144]{sample}.";
    let printed = r"See \cite[Section~3$ \frac{1}{2} $.20, pp.~143--144]{sample}.";
    let files = BTreeMap::from([("paper.tex".into(), text.into())]);
    let leaves = [Leaf {
        path: "paper.tex".into(),
        start: 0,
        end: text.len(),
    }];
    for (num, den, raw) in [
        ("1", "3", r"\frac13"),
        ("4", "5", r"\frac45"),
        ("1", "17", r"\frac1{17}"),
        ("21", "2", r"\frac{21}2"),
    ] {
        let after = printed.replace(r"\frac{1}{2}", &format!(r"\frac{{{num}}}{{{den}}}"));
        let mut actual = text.to_owned();
        for patch in transfer(
            printed,
            &after,
            &files,
            &leaves,
            true,
            &serde_json::Value::Null,
        )?
        .into_iter()
        .rev()
        {
            actual.replace_range(patch.start..patch.end, &patch.text);
        }
        assert_eq!(actual, text.replace(r"\frac12", raw));
    }
    let tokens = tokens(r"\binom nk 2026 \frac{123}{456} \fraction 12", true)?;
    assert_eq!(
        tokens.iter().map(|t| t.value).collect::<Vec<_>>(),
        [
            r"\binom",
            "n",
            "k",
            "2026",
            r"\frac",
            "{",
            "123",
            "}",
            "{",
            "456",
            "}",
            r"\fraction",
            "12"
        ]
    );
    Ok(())
}

#[test]
fn math_edits_keep_control_words_and_outside_prose_separate() -> Result<()> {
    assert!(joins_control_word(r"$x\alpha", "y"));
    assert!(!joins_control_word(r"$x\\alpha", "y"));
    assert!(!joins_control_word(r"$x\alpha", " y"));
    assert!(!joins_control_word(r"$x\alpha", "2"));
    let text = "For $x+y$.";
    let files = BTreeMap::from([("part.tex".into(), text.into())]);
    let leaves = [Leaf {
        path: "part.tex".into(),
        start: 0,
        end: text.len(),
    }];
    let mut original = text.to_owned();
    for patch in transfer(
        "For $ x + y $.",
        r"For $ x \ast y $ we have $ z $.",
        &files,
        &leaves,
        true,
        &serde_json::Value::Null,
    )?
    .into_iter()
    .rev()
    {
        original.replace_range(patch.start..patch.end, &patch.text);
    }
    assert_eq!(original, r"For $x\ast y$ we have $ z $.");
    Ok(())
}

#[test]
fn switching_control_words_and_symbols_respects_the_requested_separator() -> Result<()> {
    let fixed = r"$\lVert A\rVert_p$";
    let scaled = r"$\left\|A\right\|_p$";
    let relation = r"$\{x \mid Q(x)\}$";
    let divided = r"$\left\{ x \middle| Q(x) \right\}$";
    for (from, to, original, expected) in [
        (
            relation,
            divided,
            r"$\{x\mid Q(x)\}$",
            r"$\left\{x\middle|Q(x)\right\}$",
        ),
        (
            relation,
            divided,
            r"$\{x \mid Q(x) \}$",
            r"$\left\{x \middle| Q(x) \right\}$",
        ),
        (
            relation,
            divided,
            r"$\{x\mid  Q(x)\}$",
            r"$\left\{x\middle|  Q(x)\right\}$",
        ),
        (
            relation,
            divided,
            "$\\{x\\mid % keep\r\n Q(x)\r\n  \\}$",
            "$\\left\\{x\\middle| % keep\r\n Q(x)\r\n  \\right\\}$",
        ),
        (
            r"$\min_{i} \, \bigl\{ A \bigr\}$",
            r"$\min_{i} \bigl\{ A \bigr\}$",
            r"$\min_i\big \{ A \big\}$",
            r"$\min_i\bigl \{ A \big\}$",
        ),
        (
            r"$\sum_{i}^{n} \Biggl( x \Biggr)$",
            r"$\sum_{i}^{n} \, \Biggl( x \Biggr)$",
            r"$\sum_i^n\Biggl(x\Biggr)$",
            r"$\sum_i^n\Bigg(x\Biggr)$",
        ),
        (
            r"$\min_{i} \, \bigl( x \bigr)$",
            r"$\min_{i} \bigl( x \bigr)$",
            r"$\min_i\,\bigl(x\bigr)$",
            r"$\min_i\bigl(x\bigr)$",
        ),
        (
            r"$\max_{k} x \bigl( y \bigr)$",
            r"$\max_{k} x \, \bigl( y \bigr)$",
            r"$\max_k x\bigl(y\bigr)$",
            r"$\max_k x\, \bigl(y\bigr)$",
        ),
        (fixed, scaled, fixed, scaled),
        (scaled, fixed, scaled, fixed),
        (
            fixed,
            r"$\left\| A\right\|_p$",
            fixed,
            r"$\left\| A\right\|_p$",
        ),
        (
            fixed,
            scaled,
            r"$\lVert  A\rVert_p$",
            r"$\left\|  A\right\|_p$",
        ),
        (
            fixed,
            scaled,
            "$\\lVert\r\n  A\\rVert_p$",
            "$\\left\\|\r\n  A\\right\\|_p$",
        ),
        (
            fixed,
            scaled,
            "$\\lVert % keep\n A\\rVert_p$",
            "$\\left\\| % keep\n A\\right\\|_p$",
        ),
    ] {
        let files = BTreeMap::from([("part.tex".into(), original.into())]);
        let leaves = [Leaf {
            path: "part.tex".into(),
            start: 0,
            end: original.len(),
        }];
        let mut result = original.to_owned();
        for patch in transfer(from, to, &files, &leaves, true, &serde_json::Value::Null)?
            .into_iter()
            .rev()
        {
            result.replace_range(patch.start..patch.end, &patch.text);
        }
        assert_eq!(result, expected, "{original:?}");
    }
    Ok(())
}

#[test]
fn deleting_words_joins_the_requested_text_across_writing_systems() -> Result<()> {
    for (from, to) in [
        ("「Alpha の模型」を見る。", "「Alpha」を見る。"),
        ("（旧版 Beta）", "（Beta）"),
        ("資料 Aを使う。", "資料を使う。"),
        ("資料A の表。", "資料の表。"),
        ("one short example.", "one example."),
    ] {
        let files = BTreeMap::from([("part.tex".into(), from.into())]);
        let leaves = [Leaf {
            path: "part.tex".into(),
            start: 0,
            end: from.len(),
        }];
        for tex in [false, true] {
            let mut result = from.to_owned();
            let wrap = |s: &str| {
                if tex {
                    s.to_owned()
                } else {
                    format!("\n...\n{s}")
                }
            };
            for edit in transfer(
                &wrap(from),
                &wrap(to),
                &files,
                &leaves,
                tex,
                &serde_json::Value::Null,
            )?
            .into_iter()
            .rev()
            {
                result.replace_range(edit.start..edit.end, &edit.text);
            }
            assert_eq!(result, to);
        }
    }
    Ok(())
}

#[test]
fn insertions_keep_paragraph_boundaries_and_source_line_endings() -> Result<()> {
    for (tex, raw, before, after, expected) in [
        (
            false,
            "\\chapter{Notes}\\label{ch:notes}\r\n\r\n  本文です。",
            "#:ch_notes Notes\n\n本文です。",
            "#:ch_notes Notes\n\nまず、本文です。",
            "\\chapter{Notes}\\label{ch:notes}\r\n\r\n  まず、本文です。",
        ),
        (
            false,
            "導入です．\r\n  本文です。",
            "導入です．本文です。",
            "導入です．次に、本文です。",
            "導入です．\r\n  次に、本文です。",
        ),
        (
            false,
            "First.\r\n\r\n  Next.",
            "First.\n\nNext.",
            "First. More.\n\nNext.",
            "First. More.\r\n\r\n  Next.",
        ),
        (
            true,
            "\\section{Notes}% keep\n\\label{sec:notes}\n\n  Body.",
            "\\section{Notes}\\label{sec:notes}\n\nBody.",
            "\\section{Notes}\\label{sec:notes}\n\nNew Body.",
            "\\section{Notes}% keep\n\\label{sec:notes}\n\n  New Body.",
        ),
    ] {
        let files = BTreeMap::from([("part.tex".into(), raw.into())]);
        let leaves = [Leaf {
            path: "part.tex".into(),
            start: 0,
            end: raw.len(),
        }];
        let mut result = raw.to_owned();
        let prefix = if tex { "" } else { "\n...\n" };
        for edit in transfer(
            &format!("{prefix}{before}"),
            &format!("{prefix}{after}"),
            &files,
            &leaves,
            tex,
            &serde_json::Value::Null,
        )?
        .into_iter()
        .rev()
        {
            result.replace_range(edit.start..edit.end, &edit.text);
        }
        assert_eq!(result, expected);
    }
    Ok(())
}

#[test]
fn inline_groups_wrap_only_the_word_preserving_author_whitespace() -> Result<()> {
    let text = "a\tshort\r\n  paragraph today.";
    let files = BTreeMap::from([("part.tex".into(), text.into())]);
    let leaves = [Leaf {
        path: "part.tex".into(),
        start: 0,
        end: text.len(),
    }];
    for (after, expected) in [
        (
            r"a \emph{short} paragraph today.",
            "a\t\\emph{short}\r\n  paragraph today.",
        ),
        (
            r"a \emph{short} \textbf{paragraph} today.",
            "a\t\\emph{short}\r\n  \\textbf{paragraph} today.",
        ),
    ] {
        let mut original = text.to_owned();
        for p in transfer(
            "a short paragraph today.",
            after,
            &files,
            &leaves,
            true,
            &serde_json::Value::Null,
        )?
        .into_iter()
        .rev()
        {
            original.replace_range(p.start..p.end, &p.text);
        }
        assert_eq!(original, expected);
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Positions {
    pub(super) spans: Spans,
    pub(super) commands: Spans,
    // A TeX file can be included twice on different pages.
    // Keep the first mapped word for each individual expansion.
    first: Vec<Option<(usize, usize)>>,
}

impl Positions {
    fn record(&mut self, leaf: usize, draft: &str, start: usize, end: usize) {
        if self.first[leaf].is_some_and(|(at, _)| at <= start) {
            return;
        }
        // A delimiter like "[" may precede all printable text.
        if let Some(offset) = draft[start..end].find(char::is_alphanumeric) {
            // The first match may be a label inside a generated \anchor.
            // It has no ink, so use the following title or body instead.
            let head = &draft[..start + offset];
            let near = &head[head.ceil_char_boundary(head.len().saturating_sub(1024))..];
            if draft[start..].starts_with(r"\anchor(")
                || near
                    .rsplit_once(r"\anchor(")
                    .is_some_and(|(_, key)| !key.contains([')', '\n']))
            {
                return;
            }
            let word = (start + offset, end);
            self.first[leaf] = Some(self.first[leaf].map_or(word, |old| old.min(word)));
        }
    }

    // Forward only. Clicking the printed word still reveals the child's
    // source. Nested wrappers each cover the leaves of their active inputs.
    pub(super) fn include_targets(&self, calls: &[(Leaf, std::ops::Range<usize>)]) -> Spans {
        let mut targets = Spans::new();
        for (site, range) in calls {
            let Some(parts) = self.first.get(range.clone()) else {
                continue;
            };
            if let Some(&(a, b)) = parts.iter().flatten().min() {
                targets
                    .entry(site.path.clone())
                    .or_default()
                    .push([site.start, site.end, a, b]);
            }
        }
        targets
    }
}

/// Bidirectional UTF-8 anchors for viewing, never for committing a patch.
/// Coalesce uninterrupted literal runs, including matching whitespace.
pub(super) fn positions(
    notation: &fuzukue_v3::math::Notation,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    report: &serde_json::Value,
) -> Result<Positions> {
    let draft = &notation.text;
    let start = draft
        .match_indices("...")
        .find_map(|(i, _)| {
            if !draft[..i].ends_with(['\n', '\r']) {
                return None;
            }
            let rest = &draft[i + 3..];
            rest.starts_with(['\n', '\r'])
                .then(|| i + if rest.starts_with("\r\n") { 5 } else { 4 })
        })
        .unwrap_or(0);
    let mut output = vec![];
    lex(&draft[start..], start, 0, false, &mut output)?;
    let (input, _) = source_tokens(files, leaves)?;
    let mut positions = Positions {
        first: vec![None; leaves.len()],
        ..Positions::default()
    };
    let mut pairs = align::preview::pairs(&input, &output, leaves)?;
    nodes::fill(&mut pairs, nodes::anchors(&input, &output));
    for &(a, b) in &pairs {
        let src = input[a];
        let dest = output[b];
        let path = &leaves[src.leaf].path;
        positions.record(src.leaf, draft, dest.offset, dest.end());
        let spans = &mut positions.spans;
        if !spans.contains_key(path) {
            spans.insert(path.clone(), vec![]);
        }
        let lines = spans.get_mut(path).unwrap();
        if let Some(prev) = lines.last_mut() {
            if src.offset >= prev[1]
                && src.offset - prev[1] == dest.offset - prev[3]
                && files[path][prev[1]..src.offset] == draft[prev[3]..dest.offset]
            {
                prev[1] = src.end();
                prev[3] = dest.end();
                continue;
            }
        }
        lines.push([src.offset, src.end(), dest.offset, dest.end()]);
    }
    let mut record = |leaf: usize, span: [usize; 4]| {
        positions.record(leaf, draft, span[2], span[3]);
        positions
            .commands
            .entry(leaves[leaf].path.clone())
            .or_default()
            .push(span);
    };
    commands::anchors(notation, report, &input, &output, &pairs, &mut record);
    references::anchors(
        files,
        leaves,
        report,
        (&input, &output),
        draft,
        &pairs,
        record,
    );
    for spans in positions.commands.values_mut() {
        spans.sort_unstable_by_key(|span| span[2]);
        spans.dedup();
    }
    Ok(positions)
}

#[test]
fn repeated_includes_share_a_source_address_for_navigation() -> Result<()> {
    let chapter = format!(
        "{}ここからが後半の議論である。{}",
        "甲 ".repeat(SHORT_DOCUMENT),
        "乙 ".repeat(2000)
    );
    let source = chapter.find("後半").unwrap();
    let leaf = Leaf {
        path: "chapter.tex".into(),
        start: 0,
        end: chapter.len(),
    };
    let files = BTreeMap::from([(leaf.path.clone(), chapter)]);
    let preview = fuzukue_v3::math::for_composer("別の節。ここからが後半の議論である。末尾。");
    let page = preview.text.find("後半").unwrap();
    let positions = positions(
        &preview,
        &files,
        &[leaf.clone(), leaf],
        &serde_json::Value::Null,
    )?;
    assert!(positions.spans["chapter.tex"]
        .iter()
        .any(|&[a, b, c, d]| a <= source
            && source < b
            && c <= page
            && page < d
            && source - a == page - c));
    Ok(())
}
