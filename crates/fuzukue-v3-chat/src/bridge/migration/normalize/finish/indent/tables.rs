//! A cases arm ends at a comma, a matrix row at a semicolon. Only a
//! separator at the argument's own depth starts another source line.
use super::Change;

struct Table {
    open: usize,
    end: usize,
    separator: u8,
    rows: Vec<usize>,
}

fn separator(prefix: &str) -> Option<u8> {
    let before = prefix.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
    if before.ends_with(['\\', '.']) {
        return None;
    }
    match &prefix[before.len()..] {
        "cases" => Some(b','),
        "rcases" | "aligned" | "gathered" | "stack" | "array" | "matrix" | "mat" | "bmat"
        | "Bmat" | "vmat" | "Vmat" => Some(b';'),
        _ => None,
    }
}

// Record groups in opening order. This keeps nested matrices iterative,
// and lets a one-row argument stay compact without increasing the margin.
fn groups(body: &str) -> Vec<Table> {
    let mut tables = Vec::new();
    let mut stack = Vec::new();
    let bytes = body.as_bytes();
    let mut quoted = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => quoted = !quoted,
            b'\\' if quoted => i += 1,
            _ if quoted => {}
            b'\\' => {
                // An explicit macro terminator (\R;) belongs to the call.
                let start = i + 1;
                while bytes
                    .get(i + 1)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                {
                    i += 1;
                }
                if i >= start && bytes.get(i + 1) == Some(&b';') {
                    i += 1;
                }
            }
            b'(' | b'[' | b'{' => {
                let table = if bytes[i] == b'(' {
                    separator(&body[..i]).map(|sep| {
                        tables.push(Table {
                            open: i,
                            end: 0,
                            separator: sep,
                            rows: Vec::new(),
                        });
                        tables.len() - 1
                    })
                } else {
                    None
                };
                stack.push(table);
            }
            b')' | b']' | b'}' => {
                if let Some(Some(n)) = stack.pop() {
                    if bytes[i] == b')' {
                        tables[n].end = i;
                    }
                }
            }
            b',' | b';' => {
                if let Some(&Some(n)) = stack.last() {
                    if tables[n].separator == bytes[i] {
                        tables[n].rows.push(i);
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    tables
}

pub(super) fn format(body: &str, offset: usize, margin: &str, changes: &mut Vec<Change>) {
    if !body.contains('(') || !body.contains([',', ';']) {
        return;
    }
    let mut ends = Vec::new();
    for table in groups(body) {
        let Table {
            open, end, rows, ..
        } = table;
        if end == 0 || rows.is_empty() || body[open..end].contains('\n') {
            continue;
        }
        let close = open + 1 + body[open + 1..end].trim_end_matches([' ', '\t']).len();
        // A trailing comma is allowed in cases. It does not start a new arm.
        let rows = &rows[..rows.partition_point(|&at| at + 1 < close)];
        if rows.is_empty() {
            continue;
        }
        while ends.last().is_some_and(|&last| last < open) {
            ends.pop();
        }
        let indent = format!("{margin}    {}", "    ".repeat(ends.len()));
        ends.push(end);
        // The array column specification belongs on its opening line.
        // A row gap is the optional length following the row it modifies.
        let array = body[..open].ends_with("array");
        let start = (!array).then_some(open);
        for at in start.into_iter().chain(rows.iter().copied()) {
            let first = at + 1;
            let text = body[first..end].trim_start_matches([' ', '\t']);
            if array && text.starts_with("rowgap(") {
                continue;
            }
            changes.push(Change {
                start: offset + first,
                end: offset + end - text.len(),
                insert: format!("\n{indent}    "),
            });
        }
        changes.push(Change {
            start: offset + close,
            end: offset + end,
            insert: format!("\n{indent}"),
        });
    }
}
