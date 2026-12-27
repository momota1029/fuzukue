//! Source whitespace in a newly generated manuscript. Only indexed
//! displays can own math row separators. In particular, a backslash in a
//! quoted string, a custom command or prose is not a line break.
use super::{Change, Value};

fn rows(source: &str, start: usize, end: usize, changes: &mut Vec<Change>) {
    let Some(expr) = source.get(start..end) else {
        return;
    };
    let Some(body) = expr.strip_prefix("$$").and_then(|s| s.strip_suffix("$$")) else {
        return;
    };
    let before = &source[..start];
    let margin = before.rsplit('\n').next().unwrap_or_default();
    if !margin.trim().is_empty()
        || !source[end..]
            .split('\n')
            .next()
            .unwrap_or_default()
            .trim()
            .is_empty()
    {
        return;
    }
    // The TeX importer flattens a newline in the preceding sentence
    // to a space. Once the display has its own paragraph, retaining that
    // space leaves trailing whitespace in the source. Do not trim a
    // blank line, literal content, or an inline display.
    let above = &before[..before.len() - margin.len()];
    if above.ends_with("\n\n") {
        let line = above.trim_end_matches('\n');
        let text = line.trim_end_matches([' ', '\t']);
        if text.len() < line.len() && !text.is_empty() && !text.ends_with('\n') {
            changes.push(Change {
                start: text.len(),
                end: line.len(),
                insert: String::new(),
            });
        }
    }
    let compact = !body.contains('\n');
    if compact && (body.starts_with(':') || !body.starts_with(' ') || !body.ends_with(' ')) {
        return;
    }
    let level = changes.len();
    super::tables::format(body, start + 2, margin, changes);
    let bytes = body.as_bytes();
    let mut quoted = false;
    let mut aligned = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => quoted = !quoted,
            b'\\' if quoted => i += 1,
            // Unnumbered rows within an alignment keep the same source
            // margin as their numbered neighbours.
            b'&' if !quoted => aligned = true,
            b'\\' if i > 0 && matches!(bytes[i - 1], b' ' | b'\t') => {
                let mut right = i + 1;
                while matches!(bytes.get(right), Some(b' ' | b'\t')) {
                    right += 1;
                }
                if right > i + 1 && !matches!(bytes.get(right), None | Some(b'\n' | b'\r')) {
                    // Preserve the operator and replace just its trailing
                    // horizontal padding. Never split an existing row twice.
                    changes.push(Change {
                        start: start + 2 + i + 1,
                        end: start + 2 + right,
                        insert: format!("\n{margin}    "),
                    });
                }
            }
            _ => {}
        }
        i += 1;
    }
    if compact && (aligned || changes.len() > level) {
        changes.push(Change {
            start: start + 2,
            end: start + 2 + body.len() - body.trim_start_matches(' ').len(),
            insert: format!("\n{margin}    "),
        });
        changes.push(Change {
            start: start + 2 + body.trim_end_matches(' ').len(),
            end: end - 2,
            insert: format!("\n{margin}"),
        });
    }
}

// Two displays in one source paragraph can each contribute a pair
// of newlines around a single flattened TeX space. Keep the first
// pair and the next display's own margin.
fn display_gap(source: &str, last: usize, start: usize) -> Option<Change> {
    let gap = source.get(last..start)?.trim_end_matches([' ', '\t']);
    let middle = gap.strip_prefix("\n\n")?.strip_suffix("\n\n")?;
    if !source[..last].ends_with("$$")
        || !source[start..].starts_with("$$")
        || middle.is_empty()
        || !middle.bytes().all(|c| matches!(c, b' ' | b'\t'))
    {
        return None;
    }
    Some(Change {
        start: last + 2,
        end: last + gap.len(),
        insert: String::new(),
    })
}

fn bounds(item: &Value) -> Option<(usize, usize)> {
    Some((
        item["yu_start"].as_u64()? as usize,
        item["yu_end"].as_u64()? as usize,
    ))
}

pub(in super::super) fn spacing(source: &str, map: &Value) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut protected = Vec::new();
    let mut previous = None;
    for f in map["math"]["formulas"].as_array().into_iter().flatten() {
        if let Some((a, b)) = bounds(f) {
            protected.push((a, b));
            if !f["reason"].is_string() && f["kind"] != "inline" {
                rows(source, a, b, &mut changes);
                let item = f["item"].as_u64();
                if let Some((last, Some(id))) = previous {
                    if item == Some(id) {
                        changes.extend(display_gap(source, last, a));
                    }
                }
                previous = Some((b, item));
            } else {
                previous = None;
            }
        }
    }
    let Some(at) = source.find("\n...\n") else {
        return changes;
    };
    // Some TeX end markers have no visible text of their own. They
    // still own at least one byte so the map stays reversible.
    for (a, b) in map["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(bounds)
    {
        if a < b
            && source
                .get(a..b)
                .is_some_and(|s| s.bytes().all(|c| c == b'\n'))
        {
            protected.push((a, a + 1));
        }
    }
    protected.sort_unstable();
    let bytes = source.as_bytes();
    let mut i = at + "\n...".len();
    let mut p = 0;
    while i < bytes.len() {
        if bytes[i] != b'\n' {
            i += 1;
            continue;
        }
        let begin = i;
        while bytes.get(i) == Some(&b'\n') {
            i += 1;
        }
        if i - begin < 4 {
            continue;
        }
        // Two newlines separate paragraphs. An unmatched newline becomes
        // part of the next paragraph, so remove redundant *pairs* only.
        let checkpoint = changes.len();
        for j in begin + 1..i {
            if changes.len() - checkpoint == i - begin - 2 {
                break;
            }
            while p < protected.len() && protected[p].1 <= j {
                p += 1;
            }
            if p == protected.len() || protected[p].0 > j {
                changes.push(Change {
                    start: j,
                    end: j + 1,
                    insert: String::new(),
                });
            }
        }
        if (changes.len() - checkpoint) % 2 != 0 {
            changes.pop();
        }
    }
    changes
}
