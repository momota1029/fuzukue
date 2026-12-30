//! Project literal column widths and a tabular* measure back to the source.
//! Keep the original unit, hooks, rules and surrounding spaces.
//! The entire document is re-imported before any write.
use super::super::super::{
    normalize::length_bp,
    syntax::{branch, command, group, opaque, option},
};
use super::{BTreeMap, Leaf, Patch};
pub(super) mod alignment;

fn lines(source: &str) -> impl Iterator<Item = &str> {
    let mut fence = 0;
    source.lines().filter_map(move |line| {
        let line = line.trim();
        let ticks = line.bytes().take_while(|b| *b == b'`').count();
        if ticks >= 3 {
            if fence == 0 {
                fence = ticks;
            } else if ticks >= fence && ticks == line.len() {
                fence = 0;
            }
            return None;
        }
        (fence == 0).then_some(line)
    })
}

fn spec(line: &str) -> Option<(&str, Option<&str>)> {
    let line = line.strip_prefix(r"\table")?.trim_start();
    if !line.starts_with(['(', '[']) {
        return None;
    }
    let (options, args) = line.split_once('[')?;
    let spread = options
        .trim()
        .trim_matches(['(', ')'])
        .split(',')
        .find_map(|v| {
            let (key, value) = v.split_once('=')?;
            (key.trim() == "spread").then(|| value.trim())
        });
    let (args, end) = args.split_once(']')?;
    end.trim_start()
        .starts_with([':', '{'])
        .then_some((args, spread))
}

fn specs(source: &str) -> impl Iterator<Item = (&str, Option<&str>)> {
    lines(source).filter_map(spec)
}

fn number(s: &str) -> Option<f64> {
    if s.len() > 32 || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    s.parse::<f64>().ok().filter(|v| *v > 0. && *v < 100_000.)
}

fn dimension(column: &str) -> Option<(&str, &str)> {
    let width = column.trim().trim_matches('|').rsplit(':').next()?.trim();
    let unit = ["mm", "bp", "%"]
        .into_iter()
        .find(|suffix| width.ends_with(suffix))?;
    let value = width.strip_suffix(unit)?.trim_end();
    number(value)?;
    Some((value, unit))
}

struct Edit<'a> {
    table: usize,
    // The spread value belongs to the whole alignment.
    column: Option<usize>,
    old: &'a str,
    new: &'a str,
    unit: &'a str,
}

fn changes<'a>(before: &'a str, after: &'a str) -> Option<Vec<Edit<'a>>> {
    if !before.contains(r"\table") {
        return None;
    }
    let mut after = specs(after);
    let mut edits = Vec::new();
    for (table, (prior, spread)) in specs(before).enumerate() {
        let (next, target) = after.next()?;
        if spread != target {
            let (old, new) = (spread?, target?);
            if ![old, new]
                .iter()
                .all(|v| v.parse::<u8>().is_ok_and(|p| (1..=100).contains(&p)))
                || edits.len() >= 128
            {
                return None;
            }
            edits.push(Edit {
                table,
                column: None,
                old,
                new,
                unit: "%",
            });
        }
        if prior == next {
            continue;
        }
        let mut columns = next.split(',');
        for (column, col) in prior.split(',').enumerate() {
            let other = columns.next()?;
            if other == col {
                continue;
            }
            let (old, unit) = dimension(col)?;
            let (new, suffix) = dimension(other)?;
            if suffix != unit || edits.len() >= 128 {
                return None;
            }
            if number(old)? != number(new)? {
                edits.push(Edit {
                    table,
                    column: Some(column),
                    old,
                    new,
                    unit,
                });
            }
        }
        if columns.next().is_some() {
            return None;
        }
    }
    (after.next().is_none() && !edits.is_empty()).then_some(edits)
}

pub(in super::super) fn changed(before: &str, after: &str) -> bool {
    // Even a change we cannot project (e.g. switching units or editing an
    // opaque column type) must not disappear into a flattened printout.
    specs(before)
        .zip(specs(after))
        .any(|((a, spread), (b, target))| {
            spread != target
                || a != b
                    && a.split(',')
                        .chain(b.split(','))
                        .any(|c| dimension(c).is_some())
        })
}

// Only count top-level declarations. A 'p' can occur anywhere inside
// an @{...} or >{...} argument, including in a control sequence.
fn fixed(spec: &str, column: usize) -> Option<&str> {
    let mut s = spec.trim_start();
    let mut n = 0;
    while !s.is_empty() {
        let (kind, rest) = s.split_at_checked(1)?;
        match kind {
            "|" => s = rest,
            ">" | "<" | "@" => s = group(rest)?.1,
            "l" | "c" | "r" | "X" => {
                n += 1;
                s = rest;
            }
            "p" => {
                let (width, rest) = group(rest)?;
                if n == column {
                    return Some(width.trim());
                }
                n += 1;
                s = rest;
            }
            _ => return None,
        }
        s = s.trim_start();
    }
    None
}

struct Table<'a> {
    path: &'a str,
    env: &'a str,
    spread: Option<&'a str>,
    args: &'a str,
    tail: &'a str,
}

fn tables<'a>(files: &'a BTreeMap<String, String>, leaves: &'a [Leaf]) -> Option<Vec<Table<'a>>> {
    let mut result = Vec::new();
    let flags = BTreeMap::from([("true".into(), true), ("false".into(), false)]);
    for leaf in leaves {
        let mut s = files.get(&leaf.path)?.get(leaf.start..leaf.end)?;
        let mut resume = Vec::new();
        loop {
            let Some(i) = s.find(['\\', '%']) else {
                let Some(rest) = resume.pop() else { break };
                s = rest;
                continue;
            };
            s = &s[i..];
            if let Some(t) = opaque(s) {
                s = t;
                continue;
            }
            let (cmd, tail) = command(s)?;
            s = tail;
            if matches!(cmd, "iftrue" | "iffalse") {
                if resume.len() >= 32 {
                    return None;
                }
                let (yes, no, rest) = branch(s, &flags)?;
                resume.push(rest);
                s = if cmd == "iftrue" { yes } else { no };
                continue;
            }
            if cmd != "begin" {
                continue;
            }
            let (name, t) = group(s)?;
            let mut spread = None;
            s = match name {
                "tabular*" => {
                    let (width, rest) = group(t)?;
                    spread = Some(width.trim());
                    rest
                }
                "tabularx" => group(t)?.1,
                "tabular" | "longtable" => t,
                _ => continue,
            };
            let (args, t) = group(option(s).map_or(s, |(_, t)| t))?;
            result.push(Table {
                path: &leaf.path,
                env: name,
                spread,
                args,
                tail: t,
            });
            s = t;
        }
    }
    Some(result)
}

fn replace<'a>(width: &'a str, edit: &Edit<'_>) -> Option<(&'a str, String)> {
    let raw = width
        .trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '\\')
        .trim_end();
    let origin = width.strip_prefix(raw)?.trim_start();
    let (factor, tolerance) = match (edit.unit, origin) {
        ("%", r"\linewidth" | r"\textwidth") => (100., 5e-7),
        ("mm", "cm") => (10., 5e-7),
        ("mm", "mm") => (1., 5e-7),
        ("bp", "bp" | "mm" | "cm" | "pt" | "in") => (length_bp(&format!("1{origin}"))?, 0.0005),
        _ => return None,
    };
    let previous = if raw.is_empty() && edit.unit == "%" {
        1.
    } else {
        number(raw)?
    };
    if (previous * factor - number(edit.old)?).abs() > tolerance {
        return None;
    }
    let target = number(edit.new)?;
    if edit.column.is_none() && target == 100. {
        return Some((raw, String::new()));
    }
    // Physical lengths are normalized to 0.001 bp. Prefer a short decimal
    // such as 3.5cm to an expansion of that rounded value.
    for places in 0..=8 {
        let mut text = format!("{:.*}", places, target / factor);
        if (number(&text).unwrap_or(0.) * factor - target).abs() < tolerance {
            if raw.starts_with('.') && text.starts_with("0.") {
                text.remove(0);
            }
            return Some((raw, text));
        }
    }
    None
}

pub(super) fn project(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
) -> Option<(String, Vec<Patch>)> {
    let edits = changes(before, after)?;
    let tables = tables(files, leaves)?;
    if tables.len() != specs(before).count() {
        return None;
    }
    let mut patches = Vec::new();
    let mut clean = after.to_string();
    for edit in edits.into_iter().rev() {
        let table = tables.get(edit.table)?;
        let path = table.path;
        let source = match edit.column {
            Some(column) => fixed(table.args, column)?,
            None => table.spread?,
        };
        let (raw, text) = replace(source, &edit)?;
        let start = raw.as_ptr().addr() - files[path].as_ptr().addr();
        patches.push(Patch {
            path: path.into(),
            start,
            end: start + raw.len(),
            text,
        });
        let at = edit.new.as_ptr().addr() - after.as_ptr().addr();
        clean.replace_range(at..at + edit.new.len(), edit.old);
    }
    Some((clean, patches))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(input: &str, before: &str, after: &str) -> Option<String> {
        let path = "paper.tex".to_owned();
        let files = BTreeMap::from([(path.clone(), input.into())]);
        let leaf = Leaf {
            path,
            start: 0,
            end: input.len(),
        };
        let (clean, edits) = project(before, after, &files, &[leaf])?;
        assert_eq!(before, clean);
        let mut result = input.to_owned();
        for e in edits {
            result.replace_range(e.start..e.end, &e.text);
        }
        Some(result)
    }

    #[test]
    fn spread_and_column_widths_are_independent_edits() {
        let tex = r"\begin{tabular*}{\linewidth}[t]{@{}l@{\extracolsep{\fill}}p{.3\textwidth}l@{}}";
        let before = r"\table(spread=100, padding=6)[l,30%,l]:";
        let after = r"\table(spread=80, padding=6)[l,25%,l]:";
        let expected = tex
            .replace(r"\linewidth", r"0.8\linewidth")
            .replace(".3", ".25");
        assert_eq!(edit(tex, before, after).as_ref(), Some(&expected));
        assert_eq!(edit(&expected, after, before).as_deref(), Some(tex));
        assert!(edit(tex, after, before).is_none());
        assert!(edit(tex, before, &before.replace("100", "102")).is_none());
        assert!(edit(tex, before, &before.replace("spread", "width")).is_none());
    }

    #[test]
    fn units_keep_their_spelling_in_active_columns() {
        let original = r"\iffalse
            \begin{tabular}{p{.25\linewidth}}unused\end{tabular}
            \else
            \iftrue
              \begin{longtable}[l]{|p{.25\linewidth}|p{0.50\textwidth}|p{ 1.25 cm }|}
              A & B & C\\
              \end{longtable}
            \else
              \begin{tabular}{p{3cm}}hidden\end{tabular}
            \fi\fi";
        let before = r"```text
\table[8mm]:
```
    \table[|25%,|50%,|35.433bp|]:";
        let after = before.replace("25%,|50%,|35.433bp", "30%,|45%,|42.52bp");
        let expected = original.replace(
            r".25\linewidth}|p{0.50\textwidth}|p{ 1.25 cm",
            r".3\linewidth}|p{0.45\textwidth}|p{ 1.5 cm",
        );
        assert_eq!(edit(original, before, &after), Some(expected));
        assert_eq!(
            edit(
                r"\begin{tabular}{p{\linewidth}}",
                r"\table[100%]:",
                r"\table[80%]:"
            )
            .as_deref(),
            Some(r"\begin{tabular}{p{0.8\linewidth}}")
        );
    }

    #[test]
    fn no_guessing_on_macros_stale_dimensions_or_extra_tables() {
        for tex in [
            r"\begin{tabular}{p{\Col}}",
            r"\begin{tabular}{p{2.9cm}}",
            r"\begin{tabular}{p{3cm}}\begin{tabular}{p{3cm}}",
            r"\begin{verbatim}\begin{tabular}{p{3cm}}\end{verbatim}",
        ] {
            assert!(edit(tex, r"\table[30mm]:", r"\table[31mm]:").is_none());
        }
    }
}
