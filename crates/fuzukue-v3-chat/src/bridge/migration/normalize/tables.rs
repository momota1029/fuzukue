//! Native, editable cells for horizontal Japanese tabular environments.
//! A row contains one paragraph per cell. The typesetter measures l/c/r
//! columns after shaping and wraps p columns at their requested widths.
use super::*;

#[derive(Default, Clone)]
pub(super) struct Format {
    padding: Option<String>,
    rule: Option<String>,
    stretch: Option<u32>,
    pub(super) centered: bool,
    array: bool,
}

impl Format {
    pub(super) fn set<'a>(&mut self, cmd: &str, tail: &'a str) -> Option<&'a str> {
        if matches!(cmd, "usepackage" | "RequirePackage") {
            if let Some((names, _)) = group(skip_option(tail)) {
                self.array |= names
                    .split(',')
                    .any(|s| matches!(s.trim(), "array" | "tabularx" | "tabulary" | "ltablex"));
            }
        }
        if cmd != "setlength" {
            return None;
        }
        let (name, t) = arg(tail)?;
        let target = match name.trim() {
            r"\tabcolsep" => &mut self.padding,
            r"\arrayrulewidth" => &mut self.rule,
            _ => return None,
        };
        let (length, rest) = group(t)?;
        if length.len() > 80 {
            return None;
        }
        *target = Some(length.trim().into());
        Some(rest)
    }

    pub(super) fn stretch(&mut self, raw: &str) -> bool {
        if let Ok(v) = raw.trim().parse::<f64>() {
            if (0.2..=8.).contains(&v) {
                self.stretch = Some((v * 1000.).round() as u32);
                return true;
            }
        }
        false
    }
}

pub(super) struct Table {
    spec: String,
    rows: Vec<Line>,
    caption: Option<String>,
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

// A leading longtable caption spans all columns. Read it before comparing
// first and repeated headers, or a caption makes equal headers look different.
fn caption_row(s: &str) -> Option<(&str, &str)> {
    let start = s.trim_start();
    let ("caption", t) = command(start)? else {
        return None;
    };
    let (_, mut end) = group(skip_option(t))?;
    if let Some(t) = end.trim_start().strip_prefix(r"\label") {
        (_, end) = group(t)?;
    }
    let rest = end.trim_start().strip_prefix(r"\\")?;
    let rest = skip_option(rest.strip_prefix('*').unwrap_or(rest));
    Some((&start[..start.len() - end.len()], rest))
}

pub(super) struct Prepared {
    pub caption: Option<String>,
    pub text: String,
    head: Option<(usize, &'static str)>,
}

pub(super) fn prepare(doc: &Document, body: &str, kind: &str) -> Prepared {
    let mut cleaned = strip_comments(body);
    let mut caption = None;
    if kind == "longtable" && doc.layout.js.is_some() {
        if let Some((row, rest)) = caption_row(&cleaned) {
            caption = Some(row.to_owned());
            cleaned.drain(..cleaned.len() - rest.len());
        }
    }
    let mut head = None;
    let text = expand_rows(doc, cleaned, &mut head);
    Prepared {
        caption,
        text,
        head,
    }
}

pub(super) fn write_caption(doc: &mut Document, row: &str, depth: usize) -> Result<()> {
    // Only caption_row constructs this slice. The short title is for the
    // list of tables, not an extra line in the visible manuscript.
    let (_, t) = command(row).context("Missing longtable caption")?;
    let (text, tail) = group(skip_option(t)).context("Missing longtable title")?;
    doc.js_caption(text, tail, depth, true)?;
    Ok(())
}

fn expand_rows(
    doc: &Document,
    mut cleaned: String,
    head: &mut Option<(usize, &'static str)>,
) -> String {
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
    let mut first_head: Option<String> = None;
    let mut text = cleaned.as_str();
    let mut out = String::new();
    while !text.is_empty() {
        if let Some((token, t)) = command(text) {
            if let Some((expanded, tail)) = expand_row(doc, token, t) {
                out.push_str(&expanded);
                text = tail;
                if out.len() > 8 * 1024 * 1024 {
                    return cleaned;
                }
                continue;
            }
            match token {
                "endfirsthead" if first_head.is_none() => {
                    first_head = Some(std::mem::take(&mut out));
                }
                "endhead" => {
                    let mut repeat = true;
                    if let Some(first) = first_head.take() {
                        // longtable repeats the header on later pages.
                        // Do not add a second copy directly underneath it.
                        // A genuinely different heading stays editable.
                        let same = |s: &str| {
                            table_rows(s)
                                .iter()
                                .map(|row| {
                                    let (rule, rest) = rule(row);
                                    (rule, rest.split_whitespace().collect::<Vec<_>>().join(" "))
                                })
                                .collect::<Vec<_>>()
                        };
                        if same(&first) == same(&out) {
                            out = first;
                        } else {
                            repeat = false;
                            out = format!("{first}\n{out}");
                        }
                    }
                    // Keep one editable copy of a common header. Associate
                    // its closing rule with the header, not the first data row.
                    if repeat && !out.contains(r"\label") {
                        let rows = table_rows(&out);
                        if let Some((last, cells)) = rows.split_last() {
                            let (line, rest) = rule(last);
                            if rest.trim().is_empty() && (1..=64).contains(&cells.len()) {
                                *head = Some((cells.len(), line));
                            }
                        }
                    }
                    out.push('\n');
                }
                _ => out.push_str(&text[..text.len() - t.len()]),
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
    if let Some(first) = first_head {
        out.insert_str(0, &first);
    }
    out
}

impl Table {
    pub(super) fn resized<'s>(doc: &Document, t: &'s str) -> Option<(Self, &'s str)> {
        let (width, t) = group(t.strip_prefix('*').unwrap_or(t))?;
        let (_, t) = group(t).filter(|(h, _)| h.trim() == "!")?;
        let (body, after) = group(t)?;
        let width = doc.layout.js.as_ref()?.column_width(width)?;
        let cleaned = strip_comments(body);
        let s = cleaned.trim().strip_prefix(r"\begin{tabular}")?;
        let (table, rest) = Self::with_width(doc, s, "tabular", Some(width))?;
        rest.trim().is_empty().then_some((table, after))
    }

    pub(super) fn read<'s>(doc: &Document, text: &'s str, kind: &str) -> Option<(Self, &'s str)> {
        Self::with_width(doc, text, kind, None)
    }
    fn with_width<'s>(
        doc: &Document,
        text: &'s str,
        kind: &str,
        target: Option<i32>,
    ) -> Option<(Self, &'s str)> {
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
        let Prepared {
            caption,
            text: body,
            head,
        } = prepare(doc, body, kind);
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
        let format = &doc.table;
        let length = |s: &str| js.front_space(s, size).filter(|x| (0..=72000).contains(x));
        let pad = length(format.padding.as_deref().unwrap_or("6pt"))?;
        let stroke = length(format.rule.as_deref().unwrap_or("0.4pt"))?;
        let stretch = format.stretch.unwrap_or(1000);
        let cols = expand_columns(doc, cols)?;
        let cols = cols.trim();
        let (start, cols) = cols.strip_prefix("@{}").map_or((pad, cols), |s| (0, s));
        let (end, mut cols) = cols
            .trim_end()
            .strip_suffix("@{}")
            .map_or((pad, cols), |s| (0, s));
        let mut names = vec![];
        let mut bars = 0u32;
        let mut fixed = 0i64;
        while !cols.trim_start().is_empty() {
            let c = cols.trim_start().chars().next()?;
            cols = &cols.trim_start()[c.len_utf8()..];
            match c {
                '>' | '<' => {
                    let (_, t) = group(cols)?;
                    cols = t;
                    continue;
                }
                '|' if bars & (1 << names.len()) == 0 => bars |= 1 << names.len(),
                'l' | 'r' | 'c' if target.is_none() => names.push(c.to_string()),
                'p' => {
                    let (arg, t) = group(cols)?;
                    let width = js.column_width(arg)?;
                    fixed += i64::from(width);
                    let width_arg = arg.trim();
                    let ratio = width_arg
                        .strip_suffix(r"\linewidth")
                        .or_else(|| width_arg.strip_suffix(r"\textwidth"));
                    let column = if let Some(factor) = ratio {
                        let frac = if factor.trim().is_empty() {
                            1.
                        } else {
                            factor.trim().parse::<f64>().ok()?
                        };
                        format!("{}%", jsclasses::decimal(100. * frac))
                    } else if let Some(mm) = width_arg
                        .strip_suffix("mm")
                        .and_then(|s| s.trim().parse::<f64>().ok())
                        .filter(|n| n.is_finite() && js.mag() == 1.)
                    {
                        format!("{}mm", jsclasses::decimal(mm))
                    } else {
                        format!("{}bp", jsclasses::decimal(width as f64 / 1000.))
                    };
                    names.push(column);
                    cols = t;
                }
                _ => return None,
            }
            if names.len() > 24 {
                return None;
            }
        }
        let count = names.len();
        if count == 0 {
            return None;
        }
        let width = fixed
            + i64::from(start + end + (count as i32 - 1) * 2 * pad)
            + if format.array {
                i64::from(bars.count_ones()) * i64::from(stroke)
            } else {
                0
            };
        let scale = if let Some(target) = target {
            let factor = f64::from(target) / width as f64;
            if !(0.2..=4.).contains(&factor) {
                return None;
            }
            (factor * 1_000_000.).round() as u32
        } else {
            if width as f64 > js.measure * 1000. + 1. {
                return None;
            }
            1_000_000
        };
        let mut options = vec![];
        if size != 10 {
            options.push(format!("size={size}"));
        }
        if !(center || format.centered) {
            options.push("centered=false".to_string());
        }
        let length_arg = |n: i32| jsclasses::decimal(n as f64 / (js.mag() * 1000. * 72. / 72.27));
        if pad != length("6pt")? {
            options.push(format!("padding={}", length_arg(pad)));
        }
        if start != pad {
            options.push("left=0".to_owned());
        }
        if end != pad {
            options.push("right=0".to_owned());
        }
        if stroke != length("0.4pt")? {
            options.push(format!("stroke={}", length_arg(stroke)));
        }
        if scale != 1_000_000 {
            options.push(format!(
                "scale={}",
                jsclasses::decimal(scale as f64 / 1_000_000.)
            ));
        }
        if stretch != 1000 {
            options.push(format!(
                "stretch={}",
                jsclasses::decimal(stretch as f64 / 1000.)
            ));
        }
        if (bars != 0 || format.rule.is_some() || stretch != 1000 || target.is_some())
            && format.array
        {
            options.push("grid=true".to_owned());
        }
        for (i, name) in names.iter_mut().enumerate() {
            if bars & (1 << i) != 0 {
                name.insert(0, '|');
            }
        }
        if bars & (1 << count) != 0 {
            names.last_mut()?.push('|');
        }
        if kind == "longtable" {
            let align = match option(s).map(|p| p.0.trim()) {
                None | Some("c") => "c",
                Some("l") => "l",
                Some("r") => "r",
                _ => return None,
            };
            options.push(format!(r#"long="{align}""#));
        }
        let mut rows: Vec<Line> = vec![];
        for raw in table_rows(&body) {
            let (mut before, s) = rule(&raw);
            if kind == "longtable" && head == Some((rows.len(), before)) && before != "none" {
                rows.last_mut()?.after = before;
                before = "none";
            }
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
        if kind == "longtable" {
            if let Some((n, _)) = head.filter(|(n, _)| *n < rows.len()) {
                options.push(format!("repeat={n}"));
            }
        }
        let args = if options.is_empty() {
            String::new()
        } else {
            format!("({})", options.join(", "))
        };
        let spec = format!("{args}[{}]", names.join(","));
        (!rows.is_empty()).then_some((
            Self {
                rows,
                spec,
                caption,
            },
            tail,
        ))
    }
    pub(super) fn write(self, doc: &mut Document, depth: usize) -> Result<()> {
        if let Some(row) = &self.caption {
            write_caption(doc, row, depth)?;
        }
        doc.paragraph();
        let prior = doc.body_face;
        doc.emit(format!("\\table{}{{", self.spec));
        for line in self.rows {
            doc.paragraph();
            let mut options = vec![];
            if line.before != "none" {
                options.push(format!(r#"above="{}""#, line.before));
            }
            if line.after != "none" {
                options.push(format!(r#"below="{}""#, line.after));
            }
            let args = if options.is_empty() {
                String::new()
            } else {
                format!("({})", options.join(", "))
            };
            let multiline = line.cells.iter().any(|s| {
                s.contains(r"\newline")
                    || s.contains(r"\linebreak")
                    || s.contains(r"\par")
                    || s.contains(r"\&")
                    || s.contains('\n')
            });
            doc.emit(if multiline {
                format!("\\cells{args}{{")
            } else {
                format!("\\row{args}[")
            });
            for (n, cell) in line.cells.into_iter().enumerate() {
                if multiline {
                    doc.paragraph();
                    doc.emit(r"\cell()");
                    doc.paragraph();
                } else if n != 0 {
                    doc.emit(" & ");
                }
                // A whole paragraph is a display even when its source was
                // inline. The short row already supplies inline context.
                let inline = multiline
                    && math(&cell)
                        .is_some_and(|(open, _, _, t)| matches!(open, "$" | r"\(") && t.is_empty());
                if inline {
                    doc.emit(r"\in_text[");
                }
                doc.render(&cell, depth + 1)?;
                if inline {
                    doc.emit("]");
                }
                if doc.body_face != prior {
                    doc.set_body_face(prior);
                }
            }
            if multiline {
                doc.paragraph();
                doc.emit("}");
            } else {
                doc.emit("]");
            }
        }
        doc.paragraph();
        doc.emit("}");
        doc.paragraph();
        Ok(())
    }
}
