//! Indent the generated manuscript after markers and declarations have
//! been expanded. Inside a braced argument, four spaces can reach the PDF.
//! The colon form consumes the structural margin in the Yumark reader.
use super::{Change, Context, Result, Value};

/// The math index distinguishes a multiline display from a literal dollar
/// sign, inline math or a line of drawing commands. Work only inside the
/// delimiters, leaving inline displays and previously indented rows alone.
fn equation(source: &str, start: usize, end: usize, edits: &mut Vec<Change>) {
    let Some((open, tail)) = source.get(start..end).and_then(|s| s.split_once('\n')) else {
        return;
    };
    let Some((body, last)) = tail.rsplit_once('\n') else {
        return;
    };
    let Some(closing) = last.strip_suffix("$$").filter(|s| s.trim().is_empty()) else {
        return;
    };
    if open != "$$" && !open.starts_with("$$:") {
        return;
    }
    // A space before a closing delimiter in the TeX body can survive
    // conversion. Align it with the opener, including pre-indented bodies.
    let margin = source[..start]
        .rsplit('\n')
        .next()
        .filter(|s| s.trim().is_empty())
        .unwrap_or_default();
    if closing != margin {
        edits.push(Change {
            start: end - last.len(),
            end: end - 2,
            insert: margin.into(),
        });
    }
    let mut at = start + open.len() + 1;
    for line in body.split_inclusive('\n') {
        if !line.trim().is_empty()
            && line.len() - line.trim_start_matches(' ').len() < margin.len() + 4
        {
            edits.push(Change {
                start: at,
                end: at,
                insert: "    ".into(),
            });
        }
        at += line.len();
    }
}

pub(super) fn manuscript(source: &str, map: &Value) -> Result<Vec<Change>> {
    layout(source, map, source, Some)
}

fn layout(
    snapshot: &str,
    map: &Value,
    source: &str,
    locate: impl Fn(usize) -> Option<usize>,
) -> Result<Vec<Change>> {
    let range = |v: &Value| -> Option<(usize, usize)> {
        Some((
            v["yu_start"].as_u64()? as usize,
            v["yu_end"].as_u64()? as usize,
        ))
    };
    let mut changes = arguments(source);
    let blocks = map["items"].as_array().context("Missing items")?;
    keep_breaks(
        snapshot,
        &mut changes,
        blocks.iter().filter_map(range),
        &locate,
    );
    for f in map["math"]["formulas"].as_array().into_iter().flatten() {
        if f["reason"].is_string() || f["kind"] == "inline" {
            continue;
        }
        if let Some((start, end)) = range(f) {
            if !snapshot
                .get(start..end)
                .is_some_and(|s| s.starts_with("$$") && s.ends_with("$$") && s.contains('\n'))
            {
                continue;
            }
            if let (Some(a), Some(b)) = (locate(start), locate(end - 2)) {
                equation(source, a, b + 2, &mut changes);
            }
        }
    }
    Ok(changes)
}

mod spacing;
mod tables;
pub(super) use spacing::spacing;
mod upgrade;

enum Action<'a> {
    Text,
    Body(usize),
    Left,
    Right(&'a str),
    Close,
}

struct Line<'a> {
    start: usize,
    end: usize,
    text: &'a str,
    action: Action<'a>,
}

struct Block {
    head: usize,
    brace: usize,
    split: Option<usize>,
}

/// Return the offset just after a *complete* argument on this line.
/// A generated string such as \chars("]") can appear in a caption or in
/// the first line of the body. Quotes in ordinary prose are punctuation.
fn argument_end(text: &str) -> Option<usize> {
    let &left = text.as_bytes().first()?;
    let right = match left {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        _ => return None,
    };
    let mut depth = 1;
    let mut quoted = false;
    let mut bytes = text.bytes().enumerate().skip(1);
    while let Some((i, b)) = bytes.next() {
        if b == b'\\' {
            bytes.next();
        } else if b == b'"'
            && (quoted || left == b'(' || text[..i].trim_end().ends_with(['(', ',', '=']))
        {
            quoted = !quoted;
        } else if !quoted && b == left {
            depth += 1;
        } else if !quoted && b == right {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
    }
    None
}

/// A generated command may carry a label, options and a caption. Ignore
/// braces in those arguments and in standalone code such as drawing data.
fn opener(text: &str) -> Option<usize> {
    let mut s = text.strip_prefix('\\')?;
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let rest = s.trim_start_matches(ident);
    if rest.len() == s.len() {
        return None;
    }
    s = rest;
    if let Some(label) = s.strip_prefix(':') {
        s = label.trim_start_matches(ident);
        if s.len() == label.len() {
            return None;
        }
    }
    while s.starts_with(['(', '[']) {
        s = &s[argument_end(s)?..];
    }
    // The first line can itself contain complete, nested inline calls.
    if !s.starts_with('{') || argument_end(s).is_some() {
        return None;
    }
    Some(text.len() - s.len())
}

// Match only the stand-alone closing delimiters emitted by the importer.
// Leave empty arguments, inline text, and unpaired lines alone.
fn lines(source: &str) -> Vec<Line<'_>> {
    let Some((_, body)) = source.split_once("\n...\n") else {
        return Vec::new();
    };
    let mut start = source.len() - body.len();
    let mut lines: Vec<Line> = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();
    let mut previous = None;
    let mut fence = false;
    for raw in body.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        let text = line.trim_start_matches([' ', '\t']);
        let mut action = Action::Text;
        if text.starts_with("```") {
            fence = !fence;
        } else if fence {
            // Add the surrounding block's margin but never treat the
            // program's braces, commands or dollar signs as markup.
        } else if text == "}" {
            if let Some(Block { head, brace, split }) = blocks.pop() {
                let open = lines[head].text;
                if let Some(mid) = split {
                    // Only the last argument can use a colon. Bind the
                    // left pane locally so both documents can be indented.
                    let call = open.strip_suffix("){").filter(|head| {
                        head.starts_with(r"\minipages(") || head.starts_with(r"\split_columns(")
                    });
                    if let Some(call) = call.filter(|_| {
                        lines[head + 1..mid].iter().any(|l| !l.text.is_empty())
                            && previous != Some(mid)
                    }) {
                        lines[head].action = Action::Left;
                        lines[mid].action = Action::Right(call);
                        action = Action::Close;
                    }
                } else if previous != Some(head) || !open[brace + 1..].trim().is_empty() {
                    lines[head].action = Action::Body(brace);
                    action = Action::Close;
                }
            }
        } else if text == "}{" {
            if let Some(block) = blocks.last_mut() {
                block.split = Some(lines.len());
            }
        } else if let Some(brace) = opener(text) {
            blocks.push(Block {
                head: lines.len(),
                brace,
                split: None,
            });
        }
        if !text.is_empty() {
            previous = Some(lines.len());
        }
        let end = start + raw.len();
        lines.push(Line {
            start,
            end,
            text,
            action,
        });
        start = end;
    }
    lines
}

fn arguments(source: &str) -> Vec<Change> {
    let rows = lines(source);
    let mut edits = Vec::new();
    let mut depth = 0;
    let mut first = false;
    let mut after_display = false;
    let mut left = String::new();
    let mut previous = None;
    for (i, row) in rows.iter().enumerate() {
        if row.text.is_empty() {
            continue;
        }
        let close = matches!(row.action, Action::Close | Action::Right(_));
        let from = previous.map_or(0, |j: usize| j + 1);
        let gap = i - from;
        // A pair of line breaks separates paragraphs. A remaining
        // leading newline in the body can itself be visible (e.g. in a
        // centred slide). The last newline belongs to the outer document.
        if depth > 0 && (first || matches!(row.action, Action::Close)) {
            for blank in &rows[from..i] {
                edits.push(Change {
                    start: blank.start,
                    end: blank.end,
                    insert: String::new(),
                });
            }
        }
        previous = Some(i);
        if close {
            depth -= 1;
        }
        if matches!(row.action, Action::Close) {
            edits.push(Change {
                start: row.start,
                end: row.end,
                insert: String::new(),
            });
            first = false;
            after_display = from > 0
                && rows[from - 1].text.starts_with("$$")
                && rows[from - 1].text.trim_end().ends_with("$$");
            continue;
        }
        let end = row.start
            + source[row.start..row.end]
                .trim_end_matches(['\r', '\n'])
                .len();
        let at = end - row.text.len();
        if depth > 0 {
            let mut margin = "    ".repeat(depth);
            if first && gap % 2 == 0 && from > 0 && matches!(rows[from - 1].action, Action::Body(_))
            {
                margin.insert(0, '\n');
            }
            // A styled display can be a block of its own inside a
            // statement. The folded TeX line breaks after its closing
            // brace are not an extra indent on the next paragraph.
            let folded = after_display
                && gap > 0
                && at - row.start < 4
                && source[row.start..at].bytes().all(|c| c == b' ');
            edits.push(Change {
                start: row.start,
                end: if first || folded { at } else { row.start },
                insert: margin,
            });
        }
        first = false;
        after_display = false;
        match row.action {
            Action::Body(pos) => {
                depth += 1;
                let rest = row.text[pos + 1..].trim_start_matches([' ', '\t']);
                first = rest.is_empty();
                let mut insert = String::from(":");
                if !first {
                    insert.push('\n');
                    insert.push_str(&"    ".repeat(depth));
                }
                edits.push(Change {
                    start: at + pos,
                    end: end - rest.len(),
                    insert,
                });
            }
            Action::Left | Action::Right(_) => {
                if left.is_empty() {
                    left = "left_pane".into();
                    let mut n = 2;
                    while source.contains(&left) {
                        left = format!("left_pane{n}");
                        n += 1;
                    }
                }
                let insert = if let Action::Right(call) = row.action {
                    format!("{call}, {left}):")
                } else {
                    format!("\\my {left}:")
                };
                edits.push(Change {
                    start: at,
                    end,
                    insert,
                });
                depth += 1;
                first = true;
            }
            _ => {}
        }
    }
    edits
}

/// A paragraph break has room for two end markers. In a deeper run,
/// retain a pair of line breaks per additional pair of separately mapped
/// closings. Retaining just one would add a visible newline to the prose.
fn keep_breaks(
    source: &str,
    changes: &mut [Change],
    blocks: impl Iterator<Item = (usize, usize)>,
    locate: impl Fn(usize) -> Option<usize>,
) {
    let mut count = 0;
    for (start, end) in blocks {
        let Some(text) = source.get(start..end).filter(|v| v.trim() == "}") else {
            count = 0;
            continue;
        };
        count += 1;
        if count <= 2 || count % 2 == 0 {
            continue;
        }
        let Some(at) = locate(end - text.trim_start().len()) else {
            continue;
        };
        let j = changes.partition_point(|change| change.end <= at);
        if let Some(c) = changes
            .get_mut(j)
            .filter(|c| c.start <= at && c.insert.is_empty())
        {
            c.insert.push_str("\n\n");
        }
    }
}

/// An importer marker for an end-of-environment can occupy an entire TeX
/// item. Give it the line break at the dedent. This preserves the original
/// item indices (including cards, links and formula owners), without adding
/// bytes to the document. Never take a character from the formula itself.
pub(super) fn delimiters(source: &str, ranges: &mut [(usize, usize)]) -> bool {
    let bytes = source.as_bytes();
    for i in 0..ranges.len() {
        let (begin, end) = ranges[i];
        if begin != end {
            continue;
        }
        if i > 0
            && ranges[i - 1].1 == begin
            && ranges[i - 1].0 + 1 < begin
            && bytes.get(begin - 1) == Some(&b'\n')
        {
            ranges[i - 1].1 -= 1;
            ranges[i].0 -= 1;
        } else if i + 1 < ranges.len()
            && ranges[i + 1].0 == end
            && end + 1 < ranges[i + 1].1
            && bytes.get(end) == Some(&b'\n')
        {
            ranges[i].1 += 1;
            ranges[i + 1].0 += 1;
        } else {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests;
