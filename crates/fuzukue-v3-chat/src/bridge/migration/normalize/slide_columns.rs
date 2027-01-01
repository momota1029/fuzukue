//! An entire frame need not be a columns environment. Preserve siblings
//! before and after it, and let the renderer measure each column independently.
use super::{command, group, layout::points, option, paper::Screen, Document, Result};

struct Column<'a> {
    ratio: Option<f64>,
    width: f64,
    body: &'a str,
}

fn read(screen: Screen, raw: &str) -> Option<(char, bool, Vec<Column<'_>>)> {
    let (opts, mut rest) = option(raw).unwrap_or(("", raw));
    let mut only = screen.text_only;
    let mut align = if screen.classic && screen.align == 't' {
        't'
    } else {
        'c'
    };
    for opt in opts.split(',').map(str::trim) {
        match opt {
            "onlytextwidth" | "onlytextwidth=true" => only = true,
            "t" | "T" | "c" | "b" => align = opt.chars().next()?,
            "" => (),
            _ => return None,
        }
    }
    let (left, right) = screen.precise_margins();
    let measure = screen.width - left - right;
    let mut cols = Vec::new();
    while !rest.trim().is_empty() {
        let (key, args) = command(rest.trim_start())?;
        let (env, args) = match key {
            "column" => (false, args),
            "begin" => {
                let ("column", tail) = group(args)? else {
                    return None;
                };
                (true, tail)
            }
            _ => return None,
        };
        let (dim, after) = group(args)?;
        let dim = dim.trim();
        let (width, ratio) = if let Some(s) = dim
            .strip_suffix(r"\textwidth")
            .or_else(|| dim.strip_suffix(r"\linewidth"))
        {
            let ratio = s.trim().parse::<f64>().ok()?;
            ((ratio * 65536.).round() / 65536. * measure, Some(ratio))
        } else {
            (points(dim)?, None)
        };
        if !(24.0..=screen.width).contains(&width) || cols.len() == 16 {
            return None;
        }
        let (body, next) = if env {
            after.split_once(r"\end{column}")?
        } else {
            let i = after
                .match_indices(r"\column")
                .find(|(i, _)| command(&after[*i..]).is_some_and(|p| p.0 == "column"))
                .map_or(after.len(), |p| p.0);
            after.split_at(i)
        };
        // A drawing or an in-flow image can occupy its own line in a
        // column. Nested columns still use the picture path.
        if body.trim().is_empty()
            || [
                r"\begin{columns}",
                r"\begin{beamercolorbox}",
                r"\begin{frame}",
                r"\end{frame}",
                r"\vfill",
            ]
            .iter()
            .any(|s| body.contains(s))
        {
            return None;
        }
        cols.push(Column {
            ratio,
            width,
            body: body.trim(),
        });
        rest = next;
    }
    if cols.len() < 2 {
        return None;
    }
    let space = if only { measure } else { screen.width };
    let free = space - cols.iter().map(|c| c.width).sum::<f64>();
    if free < -0.02 {
        return None;
    }
    Some((align, only, cols))
}

impl Document {
    pub(super) fn slide_columns<'a>(
        &mut self,
        tail: &'a str,
        depth: usize,
    ) -> Result<Option<&'a str>> {
        let Some((raw, after)) = tail.split_once(r"\end{columns}") else {
            return Ok(None);
        };
        let Some((align, only, cols)) = read(self.layout.screen, raw) else {
            return Ok(None);
        };
        // A size declaration inside a minipage is local to that minipage.
        let prefix = self.text.rsplit_once(r"\begin{frame}").map_or("", |p| p.1);
        let size = prefix
            .match_indices('\\')
            .rev()
            .filter_map(|(i, _)| command(&prefix[i..]).map(|p| p.0))
            .find(|cmd| super::font(cmd).is_some())
            .unwrap_or("normalsize")
            .to_owned();
        let normal = self.layout.screen.size;
        let em = super::slide_spacing::design(normal as u8, &size)
            .or_else(|| super::font(&size))
            .map_or(normal, usize::from);
        let mut options = Vec::new();
        if align != 'c' {
            options.push(format!("align = \"{align}\""));
        }
        if em != normal {
            options.push(format!("size = {em}"));
        }
        if only {
            options.push("text_only = true".to_owned());
        }
        self.paragraph();
        if options.is_empty() {
            self.emit(r"\columns{");
        } else {
            self.emit(format!(r"\columns({}){{", options.join(", ")));
        }
        self.paragraph();
        for col in cols {
            let (key, value) = col
                .ratio
                .map_or(("fixed_column", col.width), |v| ("column", v));
            self.emit(format!(
                r"\{key}({}){{",
                super::theme::native::number(value)
            ));
            self.paragraph();
            self.text.push_str(&format!("\\{size} "));
            let previous = self.picture_width.replace(col.width);
            let spacing = self.slide_spacing.clone();
            let table = self.table.clone();
            self.table.centered = false;
            self.slide_spacing.select(&size);
            self.render(col.body, depth + 1)?;
            self.table = table;
            self.slide_spacing = spacing;
            self.picture_width = previous;
            self.paragraph();
            self.emit("}");
            self.paragraph();
        }
        self.emit("}");
        self.paragraph();
        // The generated paragraph boundary also separates the source
        // blocks. Mark a blank line or \par from the author separately.
        let (new, rest) = super::jsclasses::after_block(after);
        if new
            && !rest.is_empty()
            && !rest.starts_with("$$")
            && !matches!(
                command(rest),
                Some((
                    "begin"
                        | "end"
                        | "["
                        | "vfill"
                        | "vspace"
                        | "smallskip"
                        | "medskip"
                        | "bigskip",
                    _
                ))
            )
        {
            self.display_paragraph();
        }
        self.text.push_str(&format!("\\{size} "));
        Ok(Some(after))
    }
}
