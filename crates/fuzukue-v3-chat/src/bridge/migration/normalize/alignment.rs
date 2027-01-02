//! Keep the importer's label map for every row, then join the translated
//! ranges in a single editable Yumark alignment. Never split nested arrays,
//! grouped arguments or escaped control symbols on their own line breaks.
use super::{ams, command, environments, group, numbering, strip_comments, Document, Result};

pub(super) fn display_group(source: &str) -> &str {
    let Some((inner, after)) = group(source.trim()) else {
        return source;
    };
    if !after.trim().is_empty() {
        return source;
    }
    let mut head = inner.trim_start();
    while let Some(("color", rest)) = command(head) {
        let Some((_, rest)) = group(rest) else {
            return source;
        };
        head = rest.trim_start();
    }
    if let Some((env, _)) = head.strip_prefix(r"\begin").and_then(group) {
        if matches!(
            env,
            "aligned" | "alignedat" | "gathered" | "split" | "multlined"
        ) {
            return inner;
        }
    }
    source
}

#[test]
fn a_display_group_is_not_a_matrix_cell_or_an_exponent() {
    let raw = r"{\color{blue}\begin{aligned}a&=1\\b&=2\end{aligned}}";
    assert_eq!(display_group(raw), &raw[1..raw.len() - 1]);
    for item in [
        r"{\begin{aligned}a\\b\end{aligned}}^2",
        r"{\frac{a}{b}}",
        r"{x}^{\begin{aligned}a\\b\end{aligned}}",
    ] {
        assert_eq!(display_group(item), item);
    }
}

/// Some display math wraps individually tagged rows in an aligned block.
/// Moving only the first tag to the whole display would drop the others.
pub(super) fn tagged_rows(body: &str) -> Option<&str> {
    if body.matches(r"\tag").take(2).count() < 2 {
        return None;
    }
    let (env, content) = group(body.trim().strip_prefix(r"\begin")?)?;
    if !matches!(env, "aligned" | "alignedat" | "gathered") {
        return None;
    }
    let (inner, tail) = super::environments::parts(content, env)?;
    if !tail.trim().is_empty() {
        return None;
    }
    let inner = super::option(inner)
        .filter(|(pos, _)| matches!(pos.trim(), "t" | "c" | "b"))
        .map_or(inner, |(_, rest)| rest);
    let inner = if env == "alignedat" {
        let (count, rest) = group(inner)?;
        count.trim().parse::<usize>().ok()?;
        rest
    } else {
        inner
    };
    (rows(inner)?
        .iter()
        .filter(|line| super::numbering::tag(line).is_some())
        .count()
        >= 2)
        .then_some(inner)
}

// amsmath accepts split as the body of one display. In a surrounding
// expression it falls back to an aligned box. Only numbering commands
// can accompany the body without changing that distinction.
pub(super) fn split_equation(mut s: &str) -> bool {
    let mut found = false;
    while !s.trim_start().is_empty() {
        let Some((cmd, rest)) = command(s.trim_start()) else {
            return false;
        };
        match cmd {
            "begin" if !found => {
                let Some(("split", inner)) = group(rest) else {
                    return false;
                };
                let Some((_, tail)) = environments::parts(inner, "split") else {
                    return false;
                };
                found = true;
                s = tail;
            }
            "label" | "tag" => {
                let rest = rest.trim_start();
                let Some((_, tail)) = group(rest.strip_prefix('*').unwrap_or(rest)) else {
                    return false;
                };
                s = tail;
            }
            "notag" | "nonumber" => s = rest,
            _ => return false,
        }
    }
    found
}

// Within a box, argument, delimiter or matrix, the row breaks belong
// to the inner formula. Preserve a leading & even when some (or all)
// of the left-hand cells are empty.
pub(super) fn nested_alignment(s: &str, env: &str, split: bool) -> Option<&'static str> {
    let (body, _) = super::environments::parts(s, env)?;
    let body = super::option(body)
        .filter(|(pos, _)| matches!(pos.trim(), "t" | "c" | "b"))
        .map_or(body, |(_, rest)| rest);
    let rows = rows(body)?;
    for &row in &rows {
        let cells = columns(row)?;
        if super::numbering::tag(row).is_some() {
            return None;
        }
        match cells.as_slice() {
            [_, right] if !right.is_empty() => {}
            [left] if split && !left.is_empty() => {}
            _ => return None,
        }
    }
    (!rows.is_empty()).then_some(if split { "split" } else { "aligned" })
}

#[test]
fn split_owns_one_equation_and_allows_a_left_only_row() {
    let body = r"\begin{split}x+y\\&=z\end{split}";
    assert!(split_equation(&format!(r"\label{{eq:a}}{body}\tag*{{T}}")));
    for extra in [
        format!("{body}+z"),
        format!("u+{body}"),
        format!("{body}{body}"),
    ] {
        assert!(!split_equation(&extra));
    }
    for (inner, want) in [
        (r"x+y\\&=z", Some("split")),
        (r"x&=a&=b", None),
        (r"a&", None),
        (r"x&=a\tag{A}\\y&=b", None),
    ] {
        assert_eq!(
            nested_alignment(&format!(r"{inner}\end{{split}}"), "split", true),
            want
        );
    }
}

pub(super) fn rows(s: &str) -> Option<Vec<&str>> {
    row_slices(s, false)
}

fn row_slices(mut s: &str, keep_gap: bool) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    let mut first = s;
    let mut stack = Vec::new();
    while let Some(i) = s.find(['\\', '{']) {
        s = &s[i..];
        if s.starts_with('{') {
            s = group(s)?.1;
            continue;
        }
        let (key, rest) = command(s)?;
        match key {
            "begin" => {
                let (name, t) = group(rest)?;
                stack.push(name);
                s = t;
            }
            "end" => {
                let (name, t) = group(rest)?;
                if stack.pop() != Some(name) {
                    return None;
                }
                s = t;
            }
            "\\" | "cr" if stack.is_empty() => {
                let row = first[..first.len() - s.len()].trim();
                if !row.is_empty() {
                    out.push(row);
                }
                s = rest.strip_prefix('*').unwrap_or(rest);
                if !keep_gap {
                    s = ams::after_break(s);
                }
                first = s;
            }
            "intertext" | "shortintertext" if stack.is_empty() => return None,
            _ => s = rest,
        }
    }
    if !stack.is_empty() {
        return None;
    }
    if !first.trim().is_empty() {
        out.push(first.trim());
    }
    Some(out)
}

fn columns(mut s: &str) -> Option<Vec<&str>> {
    let mut cells = Vec::new();
    let mut first = s;
    while let Some(i) = s.find(['\\', '{', '&']) {
        s = &s[i..];
        if let Some(rest) = s.strip_prefix('&') {
            cells.push(first[..first.len() - s.len()].trim());
            first = rest;
            s = rest;
        } else if s.starts_with('{') {
            s = group(s)?.1;
        } else {
            let (cmd, t) = command(s)?;
            if cmd == "begin" {
                let (env, t) = group(t)?;
                s = super::environments::parts(t, env)?.1;
            } else {
                s = t;
            }
        }
    }
    cells.push(first.trim());
    Some(cells)
}

// The compact aligned(...) form has one pair per row. More pairs
// still belong to one display, including empty cells between &&.
pub(super) fn wide_aligned(source: &str) -> Option<Vec<Vec<&str>>> {
    let inner = source.trim().strip_prefix(r"\begin{aligned}")?;
    let (body, tail) = environments::parts(inner, "aligned")?;
    if !tail.trim().is_empty() || body.contains(r"\tag") || body.contains(r"\label") {
        return None;
    }
    let body = super::option(body)
        .filter(|(pos, _)| matches!(pos.trim(), "t" | "c" | "b"))
        .map_or(body, |(_, rest)| rest);
    let lines = rows(body)?;
    let grid = lines.into_iter().map(columns).collect::<Option<Vec<_>>>()?;
    grid.iter().any(|row| row.len() >= 4).then_some(grid)
}

// Only a top-level & rules out gather or multline. A matrix within
// a row owns its column separators and its own row breaks.
pub(super) fn unaligned_rows(s: &str) -> Option<Vec<&str>> {
    rows(s).filter(|lines| {
        lines.len() > 1
            && lines
                .iter()
                .all(|row| !row.contains('&') || columns(row).is_some_and(|cells| cells.len() == 1))
    })
}

#[test]
fn unaligned_displays_keep_nested_columns_local() {
    let inner = r"\begin{matrix}a&b\\c&d\end{matrix}";
    assert_eq!(
        unaligned_rows(&format!(r"x\\{inner}")),
        Some(vec!["x", inner])
    );
    assert!(unaligned_rows(&format!(r"x\\{inner}&y")).is_none());
    assert!(unaligned_rows(inner).is_none());
}

// Look through an invisible opening delimiter only for the two layouts
// that rcases can reproduce. Keep complex arrays on the normal path.
pub(super) fn right_cases(s: &str) -> Option<(Vec<Vec<&str>>, &str)> {
    let s = s.trim_start().strip_prefix('.')?.trim_start();
    let (env, body) = group(s.strip_prefix(r"\begin")?)?;
    let (body, tail) = super::environments::parts(body, env)?;
    let ("right", right) = command(tail.trim_start())? else {
        return None;
    };
    let ("}" | "rbrace", tail) = command(right.trim_start())? else {
        return None;
    };
    let (width, body) = match env {
        "aligned" if !body.trim_start().starts_with('[') => (2, body),
        "array" => {
            let (spec, rows) = group(body)?;
            if spec.trim() != "l" {
                return None;
            }
            (1, rows)
        }
        _ => return None,
    };
    let mut result = Vec::new();
    for row in row_slices(body, true)? {
        if (!result.is_empty() && ams::after_break(row) != row)
            || [
                r"\label",
                r"\tag",
                r"\nonumber",
                r"\notag",
                r"\hline",
                r"\multicolumn",
            ]
            .iter()
            .any(|name| row.contains(name))
        {
            return None;
        }
        let cells = columns(row)?;
        if cells.len() != width || cells.iter().any(|s| s.is_empty()) {
            return None;
        }
        result.push(cells);
    }
    (!result.is_empty()).then_some((result, tail))
}

struct ArrayCell<'a> {
    span: usize,
    body: &'a str,
}

struct ArrayRow<'a> {
    gap: Option<String>,
    rule: bool,
    cells: Vec<ArrayCell<'a>>,
}

pub(super) struct Array<'a> {
    spec: String,
    rows: Vec<ArrayRow<'a>>,
}

// Turn @{} into a zero-width column boundary. Inserted math such as
// @{\quad\Longrightarrow\quad} is a real, editable cell between two
// zero-width boundaries. Keep track of source columns for \multicolumn.
struct ArrayColumns<'a> {
    spec: String,
    positions: Vec<usize>,
    before: Vec<Option<&'a str>>,
}

impl<'a> ArrayColumns<'a> {
    fn read(mut s: &'a str) -> Option<Self> {
        let mut spec = String::new();
        let mut positions = Vec::new();
        let mut before = Vec::new();
        let mut separator = None;
        let mut n = 0;
        while !s.trim_start().is_empty() {
            s = s.trim_start();
            let ch = s.chars().next()?;
            s = &s[ch.len_utf8()..];
            match ch {
                'l' | 'c' | 'r' => {
                    positions.push(n);
                    n += 1;
                    before.push(separator.take());
                    spec.push(ch);
                }
                '|' | '@' if !spec.ends_with(['|', '@']) => {
                    spec.push(ch);
                    if ch == '@' {
                        let (value, tail) = group(s)?;
                        s = tail;
                        if !value.trim().is_empty() {
                            if n == 0
                                || value.len() > 128
                                || value.contains(['&', ';', '#'])
                                || value.contains(r"\\")
                            {
                                return None;
                            }
                            separator = Some(value.trim());
                            spec.push_str("c@");
                            n += 1;
                        }
                    }
                }
                _ => return None,
            }
            if n > 64 {
                return None;
            }
        }
        if n == 0 || separator.is_some() {
            return None;
        }
        Some(Self {
            spec,
            positions,
            before,
        })
    }

    fn cells(&self, row: &'a str) -> Option<Vec<ArrayCell<'a>>> {
        let mut cells = Vec::new();
        let mut pos = 0usize;
        for raw in columns(row)? {
            if let Some(body) = *self.before.get(pos)? {
                cells.push(ArrayCell { span: 1, body });
            }
            if let Some(("multicolumn", rest)) = command(raw) {
                let (n, rest) = group(rest)?;
                let (align, rest) = group(rest)?;
                let (body, rest) = group(rest)?;
                let count = n.trim().parse::<usize>().ok()?;
                if count < 2
                    || count > self.positions.len() - pos
                    || align.trim() != "c"
                    || body.trim().is_empty()
                    || !rest.trim().is_empty()
                {
                    return None;
                }
                let span = self.positions[pos + count - 1] - self.positions[pos] + 1;
                cells.push(ArrayCell { span, body });
                pos += count;
            } else {
                cells.push(ArrayCell { span: 1, body: raw });
                pos += 1;
            }
        }
        if pos != self.positions.len() || cells.iter().all(|v| v.body.is_empty()) {
            return None;
        }
        Some(cells)
    }
}

// Math lengths are literal TeX dimensions with at most three decimal
// places. A horizontal skip can span a page, unlike a gap between rows.
fn math_length(s: &str, limits: [f64; 3]) -> Option<(f64, &'static str)> {
    let s = s.trim();
    for (unit, limit) in ["pt", "mm", "em"].into_iter().zip(limits) {
        if let Some(amount) = s.strip_suffix(unit) {
            let amount = amount.trim();
            if !amount
                .strip_prefix(['+', '-'])
                .unwrap_or(amount)
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'.')
            {
                return None;
            }
            let n = amount.parse::<f64>().ok()?;
            let rounded = (n * 1000.).round() / 1000.;
            if !n.is_finite() || n.abs() > limit || (n - rounded).abs() > 1e-8 {
                return None;
            }
            return Some((n, unit));
        }
    }
    None
}

pub(super) fn array_gap(s: &str) -> Option<String> {
    let (n, unit) = math_length(s, [100., 35., 10.])?;
    let rounded = (n * 1000.).round() / 1000.;
    Some(if n == 0. {
        String::new()
    } else if unit == "pt" {
        rounded.to_string()
    } else {
        format!("{rounded}{unit}")
    })
}

pub(super) fn valid_hspace(s: &str) -> bool {
    math_length(s, [1000., 350., 100.]).is_some()
}

impl<'a> Array<'a> {
    pub fn read(spec: &'a str, body: &'a str) -> Option<Self> {
        let format = ArrayColumns::read(spec)?;
        let mut rows = Vec::new();
        for (i, raw) in row_slices(body, true)?.into_iter().enumerate() {
            let mut row = raw;
            let mut gap = None;
            if let Some((opt, rest)) =
                super::option(raw).filter(|_| i > 0 && ams::after_break(raw) != raw)
            {
                let length = array_gap(opt)?;
                if !length.is_empty() {
                    gap = Some(length);
                }
                row = rest.trim_start();
            }
            let mut rule = false;
            if let Some(("hline" | "toprule" | "bottomrule" | "midrule", tail)) = command(row) {
                rule = true;
                row = tail.trim_start();
            }
            let cells = if row.is_empty() {
                if i == 0 || !rule && gap.is_none() {
                    return None;
                }
                Vec::new()
            } else {
                format.cells(row)?
            };
            rows.push(ArrayRow { gap, rule, cells });
        }
        if rows.is_empty() || rows[..rows.len() - 1].iter().any(|r| r.cells.is_empty()) {
            return None;
        }
        Some(Self {
            spec: format.spec,
            rows,
        })
    }

    pub fn write(&self, doc: &mut Document, depth: usize) -> Result<()> {
        // A preceding \quad or \qquad becomes a named Yumark space.
        doc.atom(&format!(" array(\"{}\"", self.spec));
        for row in &self.rows {
            if let Some(n) = &row.gap {
                doc.atom(&format!("; rowgap({n})"));
            }
            if row.rule {
                doc.atom("; hline");
            }
            for (i, cell) in row.cells.iter().enumerate() {
                doc.atom(if i == 0 { "; " } else { " & " });
                if cell.span > 1 {
                    doc.atom(&format!("colspan({}; ", cell.span));
                }
                doc.math_cell(cell.body, depth + 1)?;
                if cell.span > 1 {
                    doc.atom(")");
                }
            }
        }
        doc.atom(") ");
        Ok(())
    }
}

impl Document {
    // A native $$:: display owns a single outer counter. Normalize the
    // rows separately to retain the same macros, aliases and annotations
    // as an ordinary equation. Group only fully numbered rows.
    pub(super) fn subequations(&mut self, body: &str) -> Result<bool> {
        let clean = strip_comments(body);
        let mut rest = clean.trim();
        let mut parent = None;
        if let Some((key, tail)) = rest.strip_prefix(r"\label").and_then(group) {
            parent = Some(key);
            rest = self.crossrefs.after_aliases(key, tail).trim_start();
        }
        let mut lines = Vec::new();
        while !rest.is_empty() {
            let Some((env, tail)) = rest.strip_prefix(r"\begin").and_then(group) else {
                return Ok(false);
            };
            let Some((inner, after)) = environments::parts(tail, env) else {
                return Ok(false);
            };
            let inner = inner.trim();
            match env {
                "equation" => lines.push(inner),
                "align" | "alignat" | "gather" | "eqnarray" => {
                    let body = if env == "alignat" {
                        let Some((_, tail)) =
                            group(inner).filter(|(n, _)| n.parse::<usize>().is_ok())
                        else {
                            return Ok(false);
                        };
                        tail
                    } else {
                        inner
                    };
                    let Some(rows) = rows(body).filter(|r| !r.is_empty()) else {
                        return Ok(false);
                    };
                    lines.extend(rows);
                }
                _ => return Ok(false),
            }
            rest = after.trim_start();
        }
        if lines.is_empty()
            || clean.len() + 32 * lines.len() > 4096
            || lines.iter().any(|s| {
                s.is_empty()
                    || s.matches(r"\label{").count() > 1
                    || numbering::suppressed(s)
                    || numbering::tag(s).is_some()
            })
        {
            return Ok(false);
        }
        self.paragraph();
        self.text.push_str(r"\begin{subequations}");
        if let Some(key) = parent {
            self.text.push_str(&format!(r"\label{{{key}}}"));
        }
        for row in lines {
            self.text.push('\n');
            self.formula(r"\begin{equation}", row, r"\end{equation}")?;
        }
        self.text.push_str("\n\\end{subequations}");
        self.paragraph();
        Ok(true)
    }

    pub(super) fn alignment(&mut self, kind: &str, body: &str) -> Result<bool> {
        let clean = strip_comments(body);
        let Some(lines) = rows(&clean).filter(|v| !v.is_empty()) else {
            return Ok(false);
        };
        if lines.iter().any(|s| s.matches(r"\label{").count() > 1) {
            return Ok(false);
        }
        self.paragraph();
        // Keep one editable display per row inside a single alignment.
        // This also preserves the column and row spacing on slides.
        self.emit("\\align{\n\n");
        for line in lines {
            self.paragraph();
            let hidden = (kind.contains('*') || super::numbering::suppressed(line))
                && super::numbering::tag(line).is_none();
            if hidden {
                self.formula(r"\[", line, r"\]")?;
            } else {
                self.formula(r"\begin{equation}", line, r"\end{equation}")?;
            }
            self.paragraph();
        }
        self.emit("}\n\n");
        self.paragraph();
        Ok(true)
    }
}

#[test]
fn math_hspace_accepts_wider_dimensions_than_rowgap() {
    for width in ["38mm", "-350mm", "1000pt", "+100em"] {
        assert!(valid_hspace(width), "{width}");
        assert_eq!(array_gap(width), None);
    }
    for width in [
        "1",
        "2ex",
        "-350.001mm",
        "1001pt",
        "101em",
        "0.0001pt",
        "1e1pt",
    ] {
        assert!(!valid_hspace(width), "{width}");
    }
}

#[cfg(test)]
#[test]
fn array_cells_respect_groups_and_inner_grids() {
    let grid = Array::read(
        "c|c",
        r"& a\\[3pt] \hline \text{A \& B}&\begin{matrix}0&1\\1&0\end{matrix}\\\hline",
    )
    .unwrap();
    assert_eq!(grid.rows.len(), 3);
    assert_eq!(
        grid.rows[0]
            .cells
            .iter()
            .map(|c| c.body)
            .collect::<Vec<_>>(),
        ["", "a"]
    );
    assert_eq!(grid.rows[1].gap.as_deref(), Some("3"));
    assert!(grid.rows[1].rule);
    assert_eq!(grid.rows[1].cells.len(), 2);
    assert!(grid.rows[2].rule && grid.rows[2].cells.is_empty());
    let diagram = Array::read(
        r"@{}c@{\quad\Longrightarrow\quad}c@{}",
        r"x&y\\[-1mm]\multicolumn{2}{c}{x+y}",
    )
    .unwrap();
    assert_eq!(diagram.spec, "@c@c@c@");
    assert_eq!(diagram.rows[0].cells[1].body, r"\quad\Longrightarrow\quad");
    assert_eq!(diagram.rows[1].cells[0].span, 3);
    assert_eq!(diagram.rows[1].gap.as_deref(), Some("-1mm"));
    for row in [
        r"a&b\\[100em]c&d",
        r"\multicolumn{3}{c}{x}",
        r"x&\multicolumn{2}{c}{y}",
        r"a&b\\[-1.0052pt]c&d",
    ] {
        assert!(Array::read("cc", row).is_none());
    }
    assert!(Array::read("cc", r"a&b\\c").is_none());
    assert!(Array::read("c|c", r"a&b\\[2ex]c&d").is_none());
}

#[test]
fn respects_groups_and_inner_grid() {
    assert_eq!(
        rows(r"a&=b\\[1ex] c&=\begin{pmatrix}1&2\\3&4\end{pmatrix}\\* d&=\substack{a\\b}").unwrap(),
        [
            r"a&=b",
            r"c&=\begin{pmatrix}1&2\\3&4\end{pmatrix}",
            r"d&=\substack{a\\b}"
        ]
    );
}
