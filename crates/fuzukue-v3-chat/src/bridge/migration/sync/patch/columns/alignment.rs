//! Project changes to existing per-row and per-cell declarations.
//! A single alignment in a compact Yumark row may name several
//! distinct TeX commands. Restrict edits to the commands themselves.
use super::super::super::super::syntax::table_fields;
use super::{command, lines, opaque, spec, tables, BTreeMap, Leaf, Patch, Table};

#[derive(PartialEq, Eq, Debug)]
struct Address {
    table: usize,
    row: usize,
    column: Option<usize>,
}

fn declarations(source: &str) -> Vec<(Address, &str)> {
    let mut found = Vec::new();
    let (mut table, mut row, mut column) = (0, 0, 0);
    for line in lines(source) {
        if spec(line).is_some() {
            table += 1;
            row = 0;
            continue;
        }
        if table == 0 {
            continue;
        }
        let (cell, side) = if let Some(args) = line.strip_prefix(r"\row(") {
            row += 1;
            let Some((opts, _)) = args.split_once(')') else {
                continue;
            };
            let side = opts.split(',').find_map(|opt| {
                let (key, value) = opt.split_once('=')?;
                (key.trim() == "align").then(|| value.trim().trim_matches('"'))
            });
            let Some(side) = side else { continue };
            (None, side)
        } else if line.starts_with(r"\row[") {
            row += 1;
            continue;
        } else if line.starts_with(r"\cells(") || line.starts_with(r"\cells:") {
            row += 1;
            column = 0;
            continue;
        } else if line.starts_with(r"\cell(") || line.starts_with(r"\shortstack(") {
            column += 1;
            continue;
        } else if let Some(side) = line
            .strip_prefix(r#"\aligned_cell(""#)
            .and_then(|s| s.strip_suffix(r#"")"#))
        {
            column += 1;
            (Some(column), side)
        } else {
            continue;
        };
        if row > 0 {
            found.push((
                Address {
                    table: table - 1,
                    row,
                    column: cell,
                },
                side,
            ));
        }
    }
    found
}

fn control(side: &str) -> Option<&'static str> {
    match side {
        "left" => Some("raggedright"),
        "center" => Some("centering"),
        "right" => Some("raggedleft"),
        _ => None,
    }
}

fn directive(mut text: &str) -> Option<&str> {
    loop {
        text = text.trim_start();
        if text.starts_with('%') {
            text = opaque(text)?;
            continue;
        }
        let (word, rest) = command(text)?;
        match word {
            "toprule" | "midrule" | "hline" => text = rest,
            "raggedright" | "centering" | "raggedleft" => return Some(word),
            _ => return None,
        }
    }
}

type Rows<'a> = Vec<Vec<Option<&'a str>>>;

fn prefixes<'a>(table: &Table<'a>) -> Option<Rows<'a>> {
    let (body, _) = table.tail.split_once(&format!(r"\end{{{}}}", table.env))?;
    let mut rows = Vec::new();
    let mut row = Vec::new();
    for (cell, end, _) in table_fields(body) {
        row.push(directive(cell));
        if end {
            rows.push(std::mem::take(&mut row));
        }
    }
    Some(rows)
}

pub(in super::super) fn project(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
) -> Option<(String, Vec<Patch>)> {
    if !before.contains(r"\table")
        || !(before.contains(r"\aligned_cell") || before.contains(r"\row("))
    {
        return None;
    }
    let old = declarations(before);
    let new = declarations(after);
    if old == new || old.len() != new.len() {
        return None;
    }
    let tables = tables(files, leaves)?;
    if tables.len() != super::specs(before).count() || tables.len() != super::specs(after).count() {
        return None;
    }
    let mut active = None;
    let mut rows = Vec::new();
    let mut edits = Vec::new();
    let mut clean = after.to_owned();
    for ((at, from), (to, side)) in old.into_iter().zip(new).rev() {
        if at != to {
            return None;
        }
        if from == side {
            continue;
        }
        let table = tables.get(at.table)?;
        if active != Some(at.table) {
            rows = prefixes(table)?;
            active = Some(at.table);
        }
        let row = rows.get(at.row - 1)?;
        let columns = match at.column {
            Some(n) => row.get(n - 1..n)?,
            None => row.as_slice(),
        };
        for old in columns {
            let word = (*old)?;
            if word != control(from)? || edits.len() >= 2048 {
                return None;
            }
            let start = word.as_ptr().addr() - files[table.path].as_ptr().addr();
            edits.push(Patch {
                path: table.path.to_owned(),
                start,
                end: start + word.len(),
                text: control(side)?.into(),
            });
        }
        let i = side.as_ptr().addr() - after.as_ptr().addr();
        clean.replace_range(i..i + side.len(), from);
    }
    Some((clean, edits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_edits_are_confined_to_declarations_in_active_rows() {
        let tex = r"\begin{tabular}{p{2cm}p{3cm}}
A \& B & $\begin{matrix}x&y\\s&t\end{matrix}$ \\[1pt]
% \raggedright Skip me & \raggedright Skip me \tabularnewline
\midrule \raggedright  Top & \raggedright\arraybackslash Title \tabularnewline
\raggedleft X & \centering Y \tabularnewline
\end{tabular}";
        let yu = r#"\table[20mm,30mm]:
    \row[A and B & Matrix]
    \row(above="mid", align="left")[Top & Title]
    \cells:
        \aligned_cell("right")
        X
        \aligned_cell("center")
        Y"#;
        let edited = yu
            .replace("left", "center")
            .replace("right", "left")
            .replace("Title", "Header");
        let apply = |input: &str, next: &str| {
            let files = BTreeMap::from([("main.tex".to_owned(), input.to_owned())]);
            let part = Leaf {
                path: "main.tex".into(),
                start: 0,
                end: input.len(),
            };
            let (clean, mut edits) = project(yu, next, &files, &[part])?;
            edits.sort_by_key(|e| e.start);
            let mut result = input.to_owned();
            for edit in edits.into_iter().rev() {
                result.replace_range(edit.start..edit.end, &edit.text);
            }
            Some((clean, result))
        };
        let expected = tex
            .replace(
                r"\raggedright  Top & \raggedright",
                r"\centering  Top & \centering",
            )
            .replace(r"\raggedleft X", r"\raggedright X");
        assert_eq!(
            apply(tex, &edited),
            Some((yu.replace("Title", "Header"), expected))
        );
        for other in [
            tex.replace(r"\raggedright  Top", r"\custom  Top"),
            tex.replace(r"\raggedleft X", r"\centering X"),
            tex.repeat(2),
        ] {
            assert!(apply(&other, &edited).is_none());
        }
        assert!(apply(tex, &edited.replace("left", "invalid")).is_none());
    }
}
