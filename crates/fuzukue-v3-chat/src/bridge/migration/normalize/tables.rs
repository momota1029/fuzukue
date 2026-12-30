//! Native, editable cells for horizontal tabular environments.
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
    // Read table declarations on a copy. A failed probe must not alter
    // the surrounding paragraph or the next table.
    fn settings<'s>(&mut self, mut s: &'s str) -> Option<&'s str> {
        loop {
            s = s.trim_start();
            if let Some(after) = opaque(s).filter(|_| s.starts_with('%')) {
                s = after;
            } else if let Some(t) = s.strip_prefix(r"\setlength") {
                let Some(rest) = self.set("setlength", t) else {
                    return Some(s);
                };
                s = rest;
            } else if let Some(decl) =
                declaration(s).filter(|d| d.name == "arraystretch" && d.count == 0)
            {
                if !self.stretch(decl.body) {
                    return None;
                }
                s = decl.tail;
            } else {
                return Some(s);
            }
        }
    }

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
    columns: Vec<ColumnStyle>,
    rows: Vec<Line>,
    caption: Option<String>,
    in_center: bool,
    notes: BTreeSet<&'static str>,
}

#[derive(Default)]
struct ColumnStyle {
    size: Option<u8>,
    color: Option<[u8; 3]>,
}

impl ColumnStyle {
    fn read(&mut self, doc: &Document, mut s: &str) {
        // Only the declarations in >{...} apply to an entire column.
        // Skip nested arguments so a colour inside a macro argument
        // cannot accidentally become the default for all later rows.
        while !s.trim_start().is_empty() {
            s = s.trim_start();
            if let Some((name, tail)) = command(s) {
                if name == "color" {
                    if let Some((color, after)) =
                        super::theme::color_argument(&doc.text[..doc.preamble_end], tail)
                    {
                        self.color = color;
                        s = after;
                        continue;
                    }
                } else if let Some(size) = font(name) {
                    self.size = Some(size);
                }
                s = tail;
            } else if let Some((_, tail)) = group(s) {
                s = tail;
            } else {
                break;
            }
        }
    }

    fn declaration(&self, index: usize) -> Option<String> {
        let mut parts = vec![];
        if let Some(n) = self.size {
            parts.push(format!("size={n}"));
        }
        if let Some([r, g, b]) = self.color {
            parts.push(format!("color=\"#{r:02X}{g:02X}{b:02X}\""));
        }
        (!parts.is_empty()).then(|| format!("\\column_style({index}, {})", parts.join(", ")))
    }
}

struct Line {
    before: &'static str,
    after: &'static str,
    gap: Option<String>,
    space_after: Option<String>,
    cells: Vec<TableCell>,
}

struct TableCell {
    // Index in the preamble, not in the list of cells in this row.
    column: usize,
    qr: Option<String>,
    text: String,
    marker: Option<String>,
    block_ink: Option<[u8; 3]>,
    align: Option<&'static str>,
    size: Option<u8>,
}

fn side(spec: &str) -> Option<&'static str> {
    Some(
        match spec
            .trim()
            .trim_start_matches("@{}")
            .trim_end_matches("@{}")
        {
            "c" => "center",
            "l" => "left",
            "r" => "right",
            _ => return None,
        },
    )
}

// A paragraph column often repeats its alignment in every row instead
// of using an array preamble. Consume the control word's trailing spaces
// here, before text normalization can turn them into visible cell padding.
fn cell_alignment(raw: &str) -> (&'static str, &str) {
    let (align, rest) = match command(raw) {
        Some(("raggedright", rest)) => ("l:", rest),
        Some(("centering", rest)) => ("c:", rest),
        Some(("raggedleft", rest)) => ("r:", rest),
        _ => return ("", raw),
    };
    let rest = rest.trim_start();
    match command(rest) {
        Some(("arraybackslash", body)) => (align, body.trim_start()),
        _ => (align, rest),
    }
}

impl TableCell {
    // An entire changed cell can be wider than the page if old and new
    // formulas are side by side. Keep both in the same column. Only split
    // a complete pair, never a change to part of a formula or sentence.
    fn revisions(text: &str) -> Option<(&str, &str)> {
        let (_, rest) = group(text.strip_prefix(r"\textcolor{red}")?)?;
        let added = rest.trim_start();
        let (_, end) = group(added.strip_prefix(r"\textcolor{blue}")?)?;
        end.trim()
            .is_empty()
            .then(|| (&text[..text.len() - rest.len()], added))
    }

    fn stack(&mut self, doc: &Document, text: &str, natural: bool) -> Option<()> {
        let revisions = doc.difference.then(|| Self::revisions(text)).flatten();
        let (old, text) = revisions.unwrap_or(("", text));
        if !text.contains(r"\shortstack") {
            if !old.is_empty() {
                // A natural-width column is exported to LaTeX as a shortstack.
                // Use its last baseline for both revisions in the preview too.
                // Paragraph and flexible columns still wrap the two paragraphs.
                if natural {
                    self.marker = Some(r#"\shortstack("center")"#.into());
                }
                self.text = format!(r"{old}\par {text}");
            }
            return Some(());
        }
        let mut s = text;
        let mut prefix = String::new();
        let mut suffix = String::new();
        while let Some((name, tail)) = command(s) {
            let arg = match name {
                "textcolor" => super::theme::color_argument("", tail)?.1,
                "textsf" | "textbf" | "textit" => tail,
                _ => break,
            };
            let (inner, end) = group(arg)?;
            if !end.trim().is_empty() {
                return None;
            }
            prefix.push_str(&s[..s.len() - arg.len()]);
            prefix.push('{');
            s = inner.trim();
            suffix.push('}');
        }
        let tail = s.strip_prefix(r"\shortstack")?;
        let (spec, tail) = option(tail).unwrap_or(("c", tail));
        let align = side(spec)?;
        let (body, end) = group(tail)?;
        if !end.trim().is_empty() || body.contains(r"\shortstack") {
            return None;
        }
        let mut lines = Vec::new();
        if !old.is_empty() {
            lines.push(old.to_string());
        }
        for (line, gap) in table_entries(body) {
            let line = line.trim();
            if gap.is_some() || line.is_empty() || line.contains('│') {
                return None;
            }
            lines.push(format!("{prefix}{line}{suffix}"));
        }
        self.marker = Some(format!(r#"\shortstack("{align}")"#));
        self.text = lines.join(r"\par ");
        Some(())
    }

    fn parse(
        doc: &Document,
        text: &str,
        column: usize,
        bold: bool,
        natural: bool,
    ) -> Option<(usize, Self)> {
        let mut cell = Self {
            column,
            qr: None,
            text: text.to_owned(),
            marker: None,
            block_ink: None,
            align: None,
            size: None,
        };
        if doc.slides && text.contains(r"\qrcode") {
            cell.qr = Some(qr::table_cell(text)?);
            return Some((1, cell));
        }
        if text.contains(r"\multicolumn") {
            let (n, tail) = group(text.strip_prefix(r"\multicolumn")?)?;
            let (spec, tail) = group(tail)?;
            let (body, tail) = group(tail)?;
            let count = n.trim().parse().ok().filter(|s| (1..=24).contains(s))?;
            let spec = spec.trim();
            let spec = spec.strip_prefix('|').unwrap_or(spec).trim();
            let align = side(spec.strip_suffix('|').unwrap_or(spec))?;
            if !tail.trim().is_empty()
                || (doc.slides && body.trim().is_empty())
                || body.contains(r"\shortstack")
                || body.contains(r"\multicolumn")
            {
                return None;
            }
            cell.marker = Some(format!(r#"\multicolumn({count}, "{align}")"#));
            if !doc.slides {
                cell.text = body.trim().to_owned();
                return Some((count, cell));
            }
            // A declaration inside a spanning cell ends with its
            // argument, even when this is the very last table row.
            // Keep it below the cell marker just like a short stack.
            if let Some((name, tail)) = command(body.trim_start())
                .filter(|(name, tail)| font(name).is_some() && !tail.trim().is_empty())
            {
                cell.size = Some(doc.slide_spacing.em_for(name).round() as u8);
                cell.text = tail.trim_start().to_owned();
            } else {
                cell.text = body.to_owned();
            }
            return Some((count, cell));
        }
        if !doc.slides {
            cell.stack(doc, text, natural)?;
        }
        if doc.slides && text.contains(r"\shortstack") {
            let mut s = text;
            while let Some((body, _)) = group(s).filter(|(_, tail)| tail.trim().is_empty()) {
                s = body.trim();
            }
            if let Some((name, tail)) = command(s).filter(|(name, _)| font(name).is_some()) {
                cell.size = Some(doc.slide_spacing.em_for(name).round() as u8);
                s = tail.trim_start();
            }
            let s = s.strip_prefix(r"\shortstack")?;
            let (spec, s) = option(s).unwrap_or(("c", s));
            let align = side(spec)?;
            let (body, tail) = group(s)?;
            if !tail.trim().is_empty() || body.trim().is_empty() {
                return None;
            }
            cell.marker = Some(format!(r#"\shortstack("{align}")"#));
            cell.text = body.into();
        }
        if bold && !cell.text.is_empty() && !cell.text.starts_with(r"\textbf{") {
            cell.text = format!(r"\textbf{{{}}}", cell.text);
        }
        Some((1, cell))
    }

    fn scoped_ink(&mut self, doc: &Document, paragraph: bool) {
        // An alignment cell is a TeX group of its own. Keep a leading
        // colour declaration local, including when its only child is
        // an inline formula. The normal textcolour path resolves both
        // named colours and explicit xcolor models.
        let text = self.text.trim_start();
        let vertical = paragraph && !text.starts_with(r"\leavevmode");
        let text = text
            .strip_prefix(r"\leavevmode")
            .unwrap_or(text)
            .trim_start();
        let Some(("color", tail)) = command(text) else {
            return;
        };
        let Some((Some([r, g, b]), body)) =
            super::theme::color_argument(&doc.text[..doc.preamble_end], tail)
        else {
            return;
        };
        if vertical && !body.trim().is_empty() && super::inline_color_body(body, false) {
            // In a p column an initial colour declaration precedes
            // the first baseline. Keep it on the paragraph, while a
            // declaration after \leavevmode is an inline colour.
            self.block_ink = Some([r, g, b]);
            self.text = body.trim_start().to_string();
        } else if super::inline_color_body(body, false) {
            self.text = format!(r"\textcolor[RGB]{{{r},{g},{b}}}{{{}}}", body.trim_start());
        }
    }

    fn explicit(&self) -> bool {
        let s = &self.text;
        self.marker.is_some()
            || self.block_ink.is_some()
            || self.qr.is_some()
            || s.contains(r"\newline")
            || s.contains(r"\linebreak")
            || s.contains(r"\par")
            || s.contains(r"\&")
            || s.contains('\n')
    }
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
    if *n > 9 || !body.contains('&') || !body.contains(r"\\") {
        if *n != 0 || !body.starts_with(r"\hline") {
            return None;
        }
        // A separator macro may add vertical glue *after* its rule.
        // Preserve that boundary until we know the table's local units.
        let text = if rule(body).1.starts_with(r"\noalign") {
            body.as_str()
        } else {
            r"\hline"
        };
        return Some((format!("{text} "), t.strip_prefix("{}").unwrap_or(t)));
    }
    // A data file can define a whole run of rows without parameters.
    // Expand once before splitting on &, including a leading rule.
    if *n == 0 {
        return Some((
            environments::substitute(body, &[])?,
            t.strip_prefix("{}").unwrap_or(t),
        ));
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
    if kind == "longtable" && (doc.layout.js.is_some() || doc.captions.live) {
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
    doc.caption(text, tail, depth, true)?;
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
    pub(super) fn inherit_ink(&mut self, ink: [u8; 3]) {
        for col in &mut self.columns {
            col.color.get_or_insert(ink);
        }
    }

    // A size declaration before tabcolsep applies to the table, not to
    // an empty inline group on the preceding line. Probe on local state
    // so an unsupported table can still follow the ordinary fallback.
    pub(super) fn sized<'s>(doc: &mut Document, s: &'s str, size: u8) -> Option<(Self, &'s str)> {
        let mut local = doc.table.clone();
        let s = local.settings(s)?;
        let (cmd, t) = command(s)?;
        let old = std::mem::replace(&mut doc.table, local);
        let previous = std::mem::replace(&mut doc.body_face.0, size);
        let result = match cmd {
            "begin" => group(t)
                .filter(|(kind, _)| {
                    matches!(*kind, "tabular" | "tabular*" | "tabularx" | "longtable")
                })
                .and_then(|(kind, rest)| Self::read(doc, rest, kind)),
            "resizebox" => Self::resized(doc, t),
            _ => None,
        };
        doc.body_face.0 = previous;
        doc.table = old;
        result
    }

    pub(super) fn resized<'s>(doc: &Document, t: &'s str) -> Option<(Self, &'s str)> {
        let (width, t) = group(t.strip_prefix('*').unwrap_or(t))?;
        let (_, t) = group(t).filter(|(h, _)| h.trim() == "!")?;
        let (body, after) = group(t)?;
        let width = doc.layout.dimensions()?.column_width(width)?;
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
        let js = doc.layout.dimensions();
        let mag = js.map_or(1., |js| js.mag());
        let measure = if doc.slides {
            let screen = doc.layout.screen;
            let (left, right) = screen.precise_margins();
            screen.width - left - right
        } else {
            js?.measure
        };
        let mut size = if doc.slides {
            doc.slide_spacing.em().round() as u8
        } else {
            doc.body_face.0
        };
        if size == 0 {
            size = 10;
        }
        let ambient = size;
        let mut s = text.trim_start();
        let mut format = doc.table.clone();
        let mut notes = BTreeSet::new();
        let kind = if center {
            loop {
                s = format.settings(s)?;
                let Some((name, tail)) = command(s) else {
                    break;
                };
                if !doc.macros.contains_key(name) {
                    if let Some((after, note)) = parameters::line_setting(name, tail) {
                        notes.insert(note);
                        s = after;
                        continue;
                    }
                }
                if font(name).is_none() {
                    break;
                }
                size = if doc.slides {
                    doc.slide_spacing.em_for(name).round() as u8
                } else {
                    font(name)?
                };
                s = tail;
            }
            let (inner, tail) = group(s.strip_prefix(r"\begin")?)?;
            if !matches!(inner, "tabular" | "tabularx" | "tabular*") {
                return None;
            }
            s = tail;
            inner
        } else {
            kind
        };
        let mut spread = None;
        if kind == "tabular*" {
            if doc.slides || target.is_some() {
                return None;
            }
            let (width, rest) = group(s)?;
            let w = width.trim();
            let factor = w
                .strip_suffix(r"\linewidth")
                .or_else(|| w.strip_suffix(r"\textwidth"))?
                .trim();
            let value = if factor.is_empty() {
                100.
            } else {
                100. * factor.parse::<f64>().ok()?
            };
            let percent = value.round();
            if !(1.0..=100.).contains(&percent) || (value - percent).abs() > 1e-6 {
                return None;
            }
            spread = Some(percent as u8);
            s = rest;
        } else if kind == "tabularx" {
            let (width, rest) = group(s)?;
            if !matches!(width.trim(), r"\linewidth" | r"\textwidth") {
                return None;
            }
            s = rest;
        }
        let (cols, t) = group(skip_option(s))?;
        let (body, t) = environments::parts(t, kind)?;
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
            || (body.contains(r"\qrcode")
                && (!doc.slides || doc.qr.count + body.matches(r"\qrcode").count() > 48))
            || [
                r"\multirow",
                r"\cline",
                r"\cmidrule",
                r"\begin",
                r"\includegraphics",
                r"\par ",
            ]
            .iter()
            .any(|c| body.contains(c))
        {
            return None;
        }
        let length = |s: &str| {
            if let Some(js) = js {
                js.front_space(s, size).filter(|x| (0..=72000).contains(x))
            } else {
                let v = layout::points(s)?;
                (0.0..=72.).contains(&v).then(|| (v * 1000.).round() as i32)
            }
        };
        // amsart sets \tabcolsep to \labelsep (5pt). An explicit 6pt
        // therefore needs to survive the move to a native AMS table.
        let default_padding = if doc.layout.ams.is_some() {
            "5pt"
        } else {
            "6pt"
        };
        let pad = length(format.padding.as_deref().unwrap_or(default_padding))?;
        let stroke = length(format.rule.as_deref().unwrap_or("0.4pt"))?;
        let stretch = format.stretch.unwrap_or(1000);
        let cols = expand_columns(doc, cols)?;
        let mut cols = cols.trim();
        let mut names = vec![];
        let mut columns = vec![];
        let mut column = ColumnStyle::default();
        let mut bold = 0u32;
        let mut align = "";
        let mut bars = 0u32;
        let mut fixed = 0i64;
        // @ replaces *both* half-gaps at a boundary. Keep the original
        // outside pads unless the preamble explicitly removed them.
        let mut separators = BTreeMap::new();
        let mut fill_at = None;
        while !cols.trim_start().is_empty() {
            let c = cols.trim_start().chars().next()?;
            cols = &cols.trim_start()[c.len_utf8()..];
            match c {
                '>' | '<' => {
                    let (style, t) = group(cols)?;
                    if c == '>' && style.contains(r"\bfseries") {
                        bold |= 1 << names.len();
                    }
                    if c == '>' {
                        if !doc.slides {
                            column.read(doc, style);
                        }
                        align = if style.contains(r"\raggedleft") {
                            "r:"
                        } else if style.contains(r"\centering") {
                            "c:"
                        } else if style.contains(r"\raggedright") {
                            "l:"
                        } else {
                            align
                        };
                    }
                    cols = t;
                    continue;
                }
                '|' if bars & (1 << names.len()) == 0 => bars |= 1 << names.len(),
                '@' => {
                    let (space, t) = group(cols)?;
                    let glue = space.split_ascii_whitespace().collect::<String>();
                    let gap = match space.trim() {
                        _ if spread.is_some()
                            && matches!(
                                glue.as_str(),
                                r"\extracolsep{\fill}" | r"\extracolsep\fill"
                            ) =>
                        {
                            if names.len() > 1 || fill_at.replace(names.len()).is_some() {
                                return None;
                            }
                            0
                        }
                        "" => 0,
                        _ if doc.slides => return None,
                        r"\quad" => length("1em")?,
                        r"\qquad" => length("2em")?,
                        other => {
                            let (arg, tail) = group(other.strip_prefix(r"\hspace")?)?;
                            if !tail.trim().is_empty() {
                                return None;
                            }
                            length(arg.trim())?
                        }
                    };
                    if separators.insert(names.len(), gap).is_some() {
                        return None;
                    }
                    cols = t;
                    continue;
                }
                'l' | 'r' | 'c' if target.is_none() || !doc.slides => names.push(c.to_string()),
                'X' if kind == "tabularx" => names.push(if doc.slides {
                    "X".into()
                } else {
                    format!("{align}X")
                }),
                'p' => {
                    let (arg, t) = group(cols)?;
                    let width_arg = arg.trim();
                    let ratio = width_arg
                        .strip_suffix(r"\linewidth")
                        .or_else(|| width_arg.strip_suffix(r"\textwidth"));
                    let width = if let Some(js) = js {
                        js.column_width(arg)?
                    } else {
                        let w = if let Some(factor) = ratio {
                            let scale = if factor.trim().is_empty() {
                                1.
                            } else {
                                factor.trim().parse::<f64>().ok()?
                            };
                            measure * scale
                        } else {
                            layout::points(width_arg)?
                        };
                        if !(1.0..=measure).contains(&w) {
                            return None;
                        }
                        (1000. * w).round() as i32
                    };
                    fixed += i64::from(width);
                    let column = if let Some(factor) = ratio {
                        let frac = if factor.trim().is_empty() {
                            1.
                        } else {
                            factor.trim().parse::<f64>().ok()?
                        };
                        format!("{}%", jsclasses::decimal(100. * frac))
                    } else if doc.slides && width_arg.ends_with("cm") {
                        format!(
                            "{}mm",
                            jsclasses::decimal(
                                width_arg.strip_suffix("cm")?.trim().parse::<f64>().ok()? * 10.
                            )
                        )
                    } else if let Some(mm) = width_arg
                        .strip_suffix("mm")
                        .and_then(|s| s.trim().parse::<f64>().ok())
                        .filter(|n| n.is_finite() && mag == 1.)
                    {
                        format!("{}mm", jsclasses::decimal(mm))
                    } else {
                        format!("{}bp", jsclasses::decimal(width as f64 / 1000.))
                    };
                    names.push(format!("{align}{column}"));
                    cols = t;
                }
                _ => return None,
            }
            if names.len() > columns.len() {
                columns.push(std::mem::take(&mut column));
            }
            align = "";
            if names.len() > 24 {
                return None;
            }
        }
        let count = names.len();
        if count == 0 {
            return None;
        }
        let start = separators.remove(&0).unwrap_or(pad);
        let end = separators.remove(&count).unwrap_or(pad);
        let gap = |i| separators.get(&i).copied().unwrap_or(2 * pad);
        // \extracolsep applies at and after its boundary. When it starts
        // at the left edge all gaps expand equally. After the first
        // column it replaces just the first fixed gap.
        let from = if fill_at == Some(1) { 2 } else { 1 };
        let first = gap(from);
        if (doc.slides && !separators.is_empty()) || (from + 1..count).any(|i| gap(i) != first) {
            // A single padding value cannot express non-uniform gaps.
            return None;
        }
        let pad = if spread.is_some() {
            if count < 2 || fill_at.is_none() || bars & 2 != 0 {
                return None;
            }
            if from == 1 || count == 2 {
                0
            } else {
                (first + 1) / 2
            }
        } else {
            (first + 1) / 2
        };
        let width = fixed
            + i64::from(start + end + (count as i32 - 1) * 2 * pad)
            + if format.array {
                i64::from(bars.count_ones()) * i64::from(stroke)
            } else {
                0
            };
        let mut options = vec![];
        if let Some(percent) = spread {
            options.push(format!("spread={percent}"));
        }
        let natural = names.iter().any(|c| matches!(c.as_str(), "l" | "r" | "c"));
        let scale = if let Some(target) = target.filter(|_| natural) {
            // l/c/r depend on the actual glyphs. Let the typesetter measure
            // them again after edits instead of guessing a scale from padding.
            let percent = (f64::from(target) / (10. * measure)).round();
            if !(1.0..=100.).contains(&percent)
                || (percent * 10. * measure).round() as i32 != target
            {
                return None;
            }
            options.push(format!("width={percent}"));
            1_000_000
        } else if let Some(target) = target {
            let factor = f64::from(target) / width as f64;
            if !(0.2..=4.).contains(&factor) {
                return None;
            }
            (factor * 1_000_000.).round() as u32
        } else {
            // A fixed Beamer tabular is an unbreakable box. It can run
            // into the right margin while still fitting on the sheet.
            let available = if doc.slides && !center && !format.centered && kind == "tabular" {
                doc.layout.screen.width - doc.layout.screen.precise_margins().0
            } else {
                measure
            };
            // A paper tabular or longtable can exceed the text measure
            // by a few points of padding. Leave the decision to the same
            // placement pass that handles wide natural columns. An X
            // column, on the other hand, needs room for its content.
            if (doc.slides || names.iter().any(|col| col.ends_with('X')))
                && width as f64 > available * 1000. + 1.
            {
                return None;
            }
            1_000_000
        };
        if size != if doc.slides { ambient } else { 10 } {
            options.push(format!("size={size}"));
        }
        if center || format.centered {
            if doc.slides && !center {
                options.push("centered=true".to_string());
            }
        } else if !doc.slides {
            options.push("centered=false".to_string());
        }
        let length_arg = |n: i32| {
            let unit = mag * 1000. * 72. / 72.27;
            let pt = n as f64 / unit;
            let neat = (pt * 100.).round() / 100.;
            jsclasses::decimal(if (neat * unit).round() as i32 == n {
                neat
            } else {
                pt
            })
        };
        if pad
            != if spread.is_some() {
                0
            } else {
                length(default_padding)?
            }
        {
            options.push(format!("padding={}", length_arg(pad)));
        }
        let outside = if spread.is_some() { 0 } else { pad };
        if start != outside {
            options.push(format!("left={}", length_arg(start)));
        }
        if end != outside {
            options.push(format!("right={}", length_arg(end)));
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
        let mut alignments = vec![None; count];
        let gap_bp = |text: &str| {
            if let Some(js) = js {
                js.front_length(text, size)
            } else if let Some(factor) = text.trim().strip_suffix("em") {
                Some(factor.trim().parse::<f64>().ok()? * f64::from(size) * 72. / 72.27)
            } else {
                layout::points(text)
            }
        };
        for (raw, gap) in table_entries(&body) {
            let (mut before, mut s) = rule(raw.trim_start());
            if kind == "longtable" && head == Some((rows.len(), before)) && before != "none" {
                rows.last_mut()?.after = before;
                before = "none";
            }
            // The gap follows the preceding row and its optional rule.
            // The exporter spells this \addlinespace even when the source
            // used \noalign{\vskip ...}. Resolve local units only once.
            if let Some((cmd @ ("noalign" | "addlinespace"), tail)) = command(s) {
                let (dim, tail) = if cmd == "noalign" {
                    let (skip, tail) = group(tail)?;
                    (skip.trim().strip_prefix(r"\vskip")?.trim(), tail)
                } else {
                    option(tail).unwrap_or(("0.5em", tail))
                };
                let bp = if doc.slides && cmd == "addlinespace" {
                    let em = if size == 11 { 10.95 } else { f64::from(size) };
                    if let Some(n) = dim.trim().strip_suffix("ex") {
                        n.parse::<f64>().ok()? * em * (4. / 9.) * 72. / 72.27
                    } else if let Some(n) = dim.trim().strip_suffix("em") {
                        n.parse::<f64>().ok()? * em * 72. / 72.27
                    } else {
                        layout::points(dim)?
                    }
                } else {
                    gap_bp(dim)?
                };
                if !(0. ..=144.).contains(&bp) {
                    return None;
                }
                let prev = rows.last_mut()?;
                if prev.space_after.is_some() || before != "none" && prev.after != "none" {
                    return None;
                }
                if before != "none" {
                    prev.after = before;
                }
                prev.space_after = Some(jsclasses::decimal(bp * 25.4 / 72.));
                (before, s) = rule(tail);
            }
            if s.trim().is_empty() {
                if before != "none" {
                    rows.last_mut()?.after = before;
                }
                continue;
            }
            let mut cells = Vec::new();
            let mut column = 0usize;
            // Leading whitespace may have been stripped from the separator
            // by a rule. Literal vertical bars were excluded before splitting.
            for raw in s.split('│') {
                let raw = raw.trim();
                if column >= count || raw.contains("\n\n") {
                    return None;
                }
                let (prefix, raw) =
                    if !doc.slides && !raw.is_empty() && !raw.starts_with(r"\multicolumn") {
                        let (prefix, body) = cell_alignment(raw);
                        let prior = alignments[column].get_or_insert(prefix);
                        if *prior != prefix {
                            *prior = "";
                        }
                        (prefix, body)
                    } else {
                        ("", raw)
                    };
                let natural = matches!(names[column].trim_matches('|'), "l" | "c" | "r");
                let (span, mut cell) =
                    TableCell::parse(doc, raw, column, bold & (1 << column) != 0, natural)?;
                if !doc.slides {
                    cell.scoped_ink(
                        doc,
                        !natural && cell.marker.is_none() && columns[column].color.is_none(),
                    );
                }
                if !natural && cell.marker.is_none() && !prefix.is_empty() {
                    cell.align = side(prefix.trim_end_matches(':'));
                }
                cells.push(cell);
                column += span;
            }
            // TeX accepts a row ending before the last column. This is
            // common in paragraph columns with \arraybackslash: a \\
            // in the first macro argument can end a row on its own.
            // Keep the next line's cells in their original columns.
            if !doc.slides {
                while column < count {
                    cells.push(TableCell::parse(doc, "", column, false, false)?.1);
                    column += 1;
                }
            }
            if column != count
                || (doc.slides
                    && cells.iter().any(TableCell::explicit)
                    && cells.iter().any(|c| c.text.is_empty()))
            {
                return None;
            }
            let gap = gap.and_then(|text| {
                let bp = gap_bp(text)?;
                (bp.abs() <= 144.).then(|| jsclasses::decimal(bp * 25.4 / 72.))
            });
            rows.push(Line {
                before,
                gap,
                space_after: None,
                after: "none",
                cells,
            });
        }
        if kind == "longtable" {
            if let Some((n, _)) = head.filter(|(n, _)| *n < rows.len()) {
                options.push(format!("repeat={n}"));
            }
        }
        // Only promote a unanimous declaration. In particular, do not
        // let a centered heading change an otherwise justified column.
        for (column, (spec, align)) in names.iter_mut().zip(alignments).enumerate() {
            if let Some(prefix) = align.filter(|s| !s.is_empty()) {
                let col = spec.trim_matches('|');
                if !matches!(col, "l" | "r" | "c") {
                    let start = usize::from(spec.starts_with('|'));
                    let end = start + col.find(':').map_or(0, |i| i + 1);
                    spec.replace_range(start..end, prefix);
                    // A spanning heading may cover this column or
                    // precede its entry, shifting its index in the row.
                    for row in &mut rows {
                        if let Some(cell) = row.cells.iter_mut().find(|c| c.column == column) {
                            cell.align = None;
                        }
                    }
                }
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
                columns,
                caption,
                in_center: doc.slides && center,
                notes,
            },
            tail,
        ))
    }
    pub(super) fn write(self, doc: &mut Document, depth: usize) -> Result<()> {
        doc.notes.extend(self.notes.into_iter().map(str::to_owned));
        if let Some(row) = &self.caption {
            write_caption(doc, row, depth)?;
        }
        doc.paragraph();
        let prior = doc.body_face;
        if self.in_center {
            doc.emit(r"\centered()");
            doc.paragraph();
        }
        doc.emit(format!("\\table{}{{", self.spec));
        for (i, column) in self.columns.iter().enumerate() {
            if let Some(declaration) = column.declaration(i + 1) {
                doc.paragraph();
                doc.emit(declaration);
            }
        }
        for mut line in self.rows {
            doc.paragraph();
            let mut options = vec![];
            if line.before != "none" {
                options.push(format!(r#"above="{}""#, line.before));
            }
            if line.after != "none" {
                options.push(format!(r#"below="{}""#, line.after));
            }
            if let Some(gap) = line.gap {
                options.push(format!("gap={gap}"));
            }
            if let Some(space) = line.space_after {
                options.push(format!("space_after={space}"));
            }
            if let Some(align) = line.cells.iter().find_map(|cell| cell.align) {
                // A header often aligns every cell the same way. Keep
                // its text in one row. Use explicit cells only when the
                // author used different alignments within that row.
                if line
                    .cells
                    .iter()
                    .all(|c| c.align == Some(align) && !c.explicit())
                {
                    options.push(format!(r#"align="{align}""#));
                } else {
                    for cell in &mut line.cells {
                        if let Some(side) = cell.align {
                            cell.marker = Some(format!(r#"\aligned_cell("{side}")"#));
                        }
                    }
                }
            }
            let args = if options.is_empty() {
                String::new()
            } else {
                format!("({})", options.join(", "))
            };
            let multiline = line.cells.iter().any(TableCell::explicit);
            doc.emit(if multiline {
                format!("\\cells{args}{{")
            } else {
                format!("\\row{args}[")
            });
            for (n, cell) in line.cells.into_iter().enumerate() {
                if multiline {
                    doc.paragraph();
                    doc.emit(cell.marker.as_deref().unwrap_or(r"\cell()"));
                    doc.paragraph();
                } else if n != 0 {
                    doc.emit(" & ");
                }
                if let Some(code) = cell.qr {
                    doc.qr.count += 1;
                    doc.emit(code);
                    continue;
                }
                if let Some(n) = cell.size {
                    doc.emit(format!("\\fit({n}){{\n\n"));
                }
                let body = &cell.text;
                // A whole paragraph is a display even when its source was
                // inline. The short row already supplies inline context.
                let inline = multiline
                    && math(body)
                        .is_some_and(|(open, _, _, t)| matches!(open, "$" | r"\(") && t.is_empty());
                let write = |doc: &mut Document| -> Result<()> {
                    if inline {
                        doc.emit(r"\in_text[");
                    }
                    doc.render(body, depth + 1)?;
                    if inline {
                        doc.emit("]");
                    }
                    Ok(())
                };
                if let Some(ink) = cell.block_ink {
                    doc.color_block(ink, write)?;
                } else {
                    write(doc)?;
                }
                if cell.size.is_some() {
                    doc.paragraph();
                    close(doc);
                }
                if doc.body_face != prior {
                    doc.set_body_face(prior);
                }
            }
            if multiline {
                doc.paragraph();
                close(doc);
            } else {
                doc.emit("]");
            }
        }
        doc.paragraph();
        close(doc);
        doc.paragraph();
        if self.in_center {
            doc.emit(r"\flush_left()");
            doc.paragraph();
        }
        Ok(())
    }
}

// A table closing brace is part of the table's font scope. Treating it
// as a list boundary would end the surrounding size before the next row.
fn close(doc: &mut Document) {
    if doc.slides {
        doc.table_ends.insert(doc.markers.len());
    }
    doc.emit("}");
}
