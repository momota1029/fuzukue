//! Native, editable cells for horizontal Japanese tabular environments.
//! A row contains one paragraph per cell. The typesetter measures l/c/r
//! columns after shaping and wraps p columns at their requested widths.
use super::*;

pub(super) struct Table {
    spec: String,
    rows: Vec<Line>,
    size: u8,
}

struct Line {
    before: &'static str,
    after: &'static str,
    cells: Vec<String>,
}

fn rule(s: &str) -> (&'static str, &str) {
    if let Some((name, tail)) = command(s.trim_start()) {
        let kind = match name {
            "toprule" => "top",
            "midrule" => "mid",
            "bottomrule" => "bottom",
            "hline" => "line",
            _ => return ("none", s),
        };
        return (kind, tail.trim_start());
    }
    ("none", s)
}

// A column declared by array.sty can take arguments just like a macro.
fn expand_columns(doc: &Document, mut text: &str) -> Option<String> {
    let mut out = String::new();
    while !text.is_empty() {
        if let Some((_, tail)) = text.starts_with('{').then(|| group(text)).flatten() {
            out.push_str(&text[..text.len() - tail.len()]);
            text = tail;
            continue;
        }
        let c = text.chars().next()?;
        text = &text[c.len_utf8()..];
        if let Some((n, body)) = doc.extensions.columns.get(&c) {
            let mut args = vec![];
            for _ in 0..*n {
                let (v, t) = arg(text)?;
                args.push(v);
                text = t;
            }
            out.push_str(&environments::substitute(body, &args)?);
        } else {
            out.push(c);
        }
        if out.len() > 4096 {
            return None;
        }
    }
    Some(out)
}

fn expand_row<'s>(doc: &Document, token: &str, t: &'s str) -> Option<(String, &'s str)> {
    let (n, body) = doc.macros.get(token)?;
    if *n == 0 && body.starts_with(r"\hline") {
        return Some((r"\hline ".into(), t));
    }
    if *n == 0 || *n > 9 || !body.contains('&') || !body.contains(r"\\") {
        return None;
    }
    let mut args = vec![];
    let mut s = t;
    for _ in 0..*n {
        let (v, t) = group(s)?;
        args.push(v);
        s = t;
    }
    Some((environments::substitute(body, &args)?, s))
}

pub(super) fn expand_body(doc: &Document, body: &str) -> String {
    let mut cleaned = strip_comments(body);
    // Inline one-column nested tables retain every row in reading order.
    let mut from = 0;
    while let Some(at) = cleaned[from..].find(r"\begin{tabular}").map(|n| n + from) {
        let start = at + r"\begin{tabular}".len();
        let Some((spec, t)) = group(skip_option(&cleaned[start..])) else {
            break;
        };
        let Some((inside, after)) = environments::parts(t, "tabular") else {
            break;
        };
        if !matches!(spec.trim(), "l" | "c" | "r") {
            from = start;
            continue;
        }
        let end = cleaned.len() - after.len();
        let replacement = table_rows(inside).join("　");
        cleaned.replace_range(at..end, &replacement);
        from = at + replacement.len();
    }
    let mut text = cleaned.as_str();
    let mut out = String::new();
    while !text.is_empty() {
        if let Some((token, t)) = command(text) {
            if let Some((expanded, tail)) = expand_row(doc, token, t) {
                out.push_str(&expanded);
                text = tail;
                if out.len() > 8 * 1024 * 1024 {
                    return body.into();
                }
                continue;
            }
            if token != "endhead" {
                out.push_str(&text[..text.len() - t.len()]);
            }
            text = t;
        } else {
            let len = if let Some((_, t)) = text.starts_with('{').then(|| group(text)).flatten() {
                text.len() - t.len()
            } else {
                text.chars().next().unwrap().len_utf8()
            };
            out.push_str(&text[..len]);
            text = &text[len..];
        }
    }
    out
}

impl Table {
    pub(super) fn read<'s>(doc: &Document, text: &'s str, kind: &str) -> Option<(Self, &'s str)> {
        let center = kind == "center";
        let js = doc.layout.js.as_ref()?;
        let mut size = doc.body_face.0;
        if size == 0 {
            size = 10;
        }
        let mut s = text.trim_start();
        if center {
            if let Some((n, tail)) = command(s).and_then(|(c, t)| font(c).map(|n| (n, t))) {
                size = n;
                s = tail.trim_start();
            }
            s = s.strip_prefix(r"\begin{tabular}")?;
        }
        let (cols, t) = group(skip_option(s))?;
        let (body, t) = environments::parts(
            t,
            if kind == "longtable" {
                "longtable"
            } else {
                "tabular"
            },
        )?;
        let body = expand_body(doc, body);
        let tail = if center {
            t.trim_start().strip_prefix(r"\end{center}")?
        } else {
            t
        };
        if body.contains('│')
            || [
                r"\multicolumn",
                r"\multirow",
                r"\cline",
                r"\cmidrule",
                r"\begin",
                r"\shortstack",
                r"\includegraphics",
                r"\qrcode",
                r"\par ",
            ]
            .iter()
            .any(|c| body.contains(c))
        {
            return None;
        }
        let pad = js.space("6pt")?;
        let cols = expand_columns(doc, cols)?;
        let cols = cols.trim();
        let (start, cols) = cols.strip_prefix("@{}").map_or((pad, cols), |s| (0, s));
        let (end, mut cols) = cols
            .trim_end()
            .strip_suffix("@{}")
            .map_or((pad, cols), |s| (0, s));
        let mut names = vec![];
        let mut fixed = 0;
        while !cols.trim_start().is_empty() {
            let c = cols.trim_start().chars().next()?;
            cols = &cols.trim_start()[c.len_utf8()..];
            match c {
                '>' | '<' => {
                    let (_, t) = group(cols)?;
                    cols = t;
                    continue;
                }
                'l' | 'r' | 'c' => names.push(c.to_string()),
                'p' => {
                    let (arg, t) = group(cols)?;
                    let width = js.column_width(arg)?;
                    fixed += width;
                    names.push(format!("p{width}"));
                    cols = t;
                }
                _ => return None,
            }
            if names.len() > 24 {
                return None;
            }
        }
        let count = names.len();
        if count == 0
            || f64::from(fixed + start + end + (count as i32 - 1) * 2 * pad)
                > js.measure * 1000. + 1.
        {
            return None;
        }
        let spec = format!(
            "{} {start} {} {end} {}",
            u8::from(center),
            pad * 2,
            names.join(",")
        );
        let mut rows: Vec<Line> = vec![];
        for raw in table_rows(&body) {
            let (before, s) = rule(&raw);
            if s.trim().is_empty() {
                if before != "none" {
                    rows.last_mut()?.after = before;
                }
                continue;
            }
            let cells: Vec<_> = s.split("　│　").map(|v| v.trim().to_owned()).collect();
            if cells.len() != count || cells.iter().any(|c| c.is_empty() || c.contains("\n\n")) {
                return None;
            }
            rows.push(Line {
                before,
                after: "none",
                cells,
            });
        }
        (!rows.is_empty()).then_some((Self { rows, spec, size }, tail))
    }
    pub(super) fn write(self, doc: &mut Document, depth: usize) -> Result<()> {
        doc.paragraph();
        let prior = doc.body_face;
        doc.emit(format!("\\tex_tabular({},\"{}\"){{", self.size, self.spec));
        for line in self.rows {
            doc.paragraph();
            doc.emit(format!(
                "\\tex_row(\"{}\",\"{}\"){{",
                line.before, line.after
            ));
            for cell in line.cells {
                doc.paragraph();
                // An isolated inline formula must not become a display
                // merely because it occupies the whole cell.
                let inline = math(&cell)
                    .is_some_and(|(open, _, _, t)| matches!(open, "$" | r"\(") && t.is_empty());
                if inline {
                    doc.emit(r"\tex_inline[");
                }
                doc.render(&cell, depth + 1)?;
                if inline {
                    doc.emit("]");
                }
                if doc.body_face != prior {
                    doc.set_body_face(prior);
                }
            }
            doc.paragraph();
            doc.emit("}");
        }
        doc.paragraph();
        doc.emit("}");
        doc.paragraph();
        Ok(())
    }
}

pub(super) const HELPERS: &str = r#"my tex_signal(name: str) = span {font:standard,kind:"statement-end",content:"",target:cite "layout" name}
my tex_inline(d: _ -> [typography] phrase) = d(paper {site:"",})
my tex_tabular(size: int, spec: str, d: _ -> [typography] rows) =
    my body = fragment d
    rows {items:[tex_signal ("table " + size.show + " " + spec)] + body.items + [tex_signal "endtable"],}
my tex_row(before: str, after: str, d: _ -> [typography] rows) =
    my body = fragment d
    rows {items:[tex_signal ("row " + before + " " + after)] + body.items,}
"#;
