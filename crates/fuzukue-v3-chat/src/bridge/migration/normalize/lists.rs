//! A simple enumitem list keeps ordinary Yumark list items. Its style
//! belongs to the group, not to the current position of any item.
use super::*;

pub(super) struct Items<'a> {
    style: &'static str,
    left: i32,
    sep: i32,
    start: u32,
    pub values: Vec<&'a str>,
}

impl<'a> Items<'a> {
    pub fn read(doc: &Document, kind: &str, tail: &'a str) -> Option<(Self, &'a str)> {
        let js = doc.layout.js.as_ref()?;
        let (args, tail) = option(tail).unwrap_or(("", tail));
        let (body, rest) = tail.split_once(&format!("\\end{{{kind}}}"))?;
        if body.contains(r"\begin{") || body.contains("\n\n") || body.contains(r"\[") {
            return None;
        }
        let mut style = if kind == "itemize" {
            "bullet"
        } else {
            "decimal"
        };
        let mut start = 1;
        let mut left = js.space(if js.xe { "2.5em" } else { "3zw" })?;
        let mut sep = if js.xe { js.space("4pt")? } else { 0 };
        for opt in args.split(',') {
            let (key, v) = opt.split_once('=').unwrap_or((opt, ""));
            let v = v.trim();
            match key.trim() {
                "leftmargin" => left = js.space(v)?,
                "itemsep" => sep = js.space(v)?,
                "nosep" | "noitemsep" => sep = 0,
                "label" => {
                    style = match v {
                        r"(\alph*)" => "alpha",
                        r"(\Alph*)" => "Alpha",
                        r"\alph*." => "alpha-dot",
                        r"(\arabic*)" => "paren",
                        r"\arabic*." => "decimal",
                        r"\arabic*)" => "right",
                        r"\textbullet" => "bullet",
                        _ => return None,
                    }
                }
                "start" => start = v.parse().ok()?,
                _ => {}
            }
        }
        if !(1..=100000).contains(&start) || left <= 0 || left as f64 > js.measure * 500. || sep < 0
        {
            return None;
        }
        let mut s = body;
        let mut last = None;
        let mut values = vec![];
        while !s.is_empty() {
            if let Some(tail) = opaque(s)
                .or_else(|| s.starts_with('{').then(|| group(s)).flatten().map(|v| v.1))
                .or_else(|| math(s).map(|v| v.3))
            {
                s = tail;
            } else if let Some((cmd, t)) = command(s) {
                if cmd == "item" {
                    if option(t).is_some() {
                        return None;
                    }
                    if let Some(at) = last {
                        values.push(body[at..body.len() - s.len()].trim());
                    } else if !body[..body.len() - s.len()].trim().is_empty() {
                        return None;
                    }
                    last = Some(body.len() - t.len());
                }
                s = t;
            } else {
                s = &s[s.chars().next()?.len_utf8()..];
            }
        }
        values.push(body[last?..].trim());
        if values.iter().any(|s| s.is_empty()) {
            return None;
        }
        Some((
            Self {
                style,
                left,
                sep,
                start,
                values,
            },
            rest,
        ))
    }

    // amsthm can put the first item and the theorem name on one line.
    // Keep this one inline and start the following native group at n+1.
    pub fn lead(&mut self, doc: &mut Document, depth: usize, proof: bool) -> Result<()> {
        let n = self.start;
        let c = char::from(b'a' + ((n - 1) % 26) as u8);
        let label = match self.style {
            "alpha" => format!("({c})"),
            "Alpha" => format!("({})", c.to_ascii_uppercase()),
            "alpha-dot" => format!("{c}."),
            "paren" => format!("({n})"),
            "right" => format!("{n})"),
            "bullet" => "•".into(),
            _ => format!("{n}."),
        };
        let mut sep = 500;
        if let Some(js) = doc.layout.js.as_ref().filter(|_| proof) {
            // The first nested label is right-aligned inside \leftmargin.
            // Latin Modern widths in thousandths of a quad.
            let em = js.space("1em").unwrap_or(9963).max(1);
            sep = (js.space("0.5zw").unwrap_or(em / 2) * 1000 + em / 2) / em;
            let width: i32 = label
                .chars()
                .map(|c| match c {
                    '.' => 278,
                    '(' | ')' => 389,
                    'A'..='Z' => 750,
                    _ => 500,
                })
                .sum();
            let lead = ((self.left * 1000 + em / 2) / em - sep - width).max(0);
            doc.emit(format!(r"\glue({lead})"));
        }
        doc.emit(format!("\\tex_char(\"{label}\")"));
        doc.emit(format!(r"\glue({sep})"));
        doc.render(self.values[0], depth + 1)
    }

    pub fn write(self, doc: &mut Document, depth: usize, skip: usize) -> Result<()> {
        if skip >= self.values.len() {
            return Ok(());
        }
        doc.paragraph();
        doc.emit(format!(
            "\\tex_items(\"{}\",{},{},{}){{",
            self.style,
            self.left,
            self.sep,
            self.start + skip as u32
        ));
        for item in self.values.into_iter().skip(skip) {
            doc.paragraph();
            doc.emit(if self.style == "bullet" { "- " } else { "1. " });
            doc.render(item, depth + 1)?;
        }
        doc.paragraph();
        doc.emit("}");
        doc.paragraph();
        Ok(())
    }
}

pub(super) const HELPERS: &str = r#"my tex_items(style: str, left: int, sep: int, start: int, d: _ -> [typography] rows) =
    my body = fragment d
    my prefix = style + " " + left.show + " " + sep.show + " " + start.show
    my parts = body.items.map: \p ->
        if p.kind == "list-start" or p.kind == "list-item": tex_label ("list-next " + prefix) p
        else: p
    my start_group = span {font:standard,kind:"statement-end",content:"",target:cite "layout" "list-group"}
    rows {items:[start_group] + parts,}
"#;
