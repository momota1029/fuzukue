//! An entire frame need not be a columns environment. Preserve siblings
//! before and after it, and let the renderer measure each column independently.
use super::{command, group, layout::points, option, paper::Screen, Document, Result};

struct Column<'a> {
    x: f64,
    width: f64,
    body: &'a str,
}

fn read(screen: Screen, raw: &str) -> Option<(char, Vec<Column<'_>>)> {
    let (opts, mut rest) = option(raw).unwrap_or(("", raw));
    let mut only = screen.text_only;
    let mut align = 'c';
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
        let width = if let Some(s) = dim
            .strip_suffix(r"\textwidth")
            .or_else(|| dim.strip_suffix(r"\linewidth"))
        {
            let ratio = s.trim().parse::<f64>().ok()?;
            (ratio * 65536.).round() / 65536. * measure
        } else {
            points(dim)?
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
        // Keep nested and graphical panels on the existing picture path.
        if body.trim().is_empty()
            || [
                r"\begin{columns}",
                r"\begin{tikzpicture}",
                r"\includegraphics",
                r"\begin{tabular",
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
            x: 0.,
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
    let gap = free.max(0.) / if only { cols.len() - 1 } else { cols.len() + 1 } as f64;
    let mut x = if only { left } else { gap };
    for col in &mut cols {
        col.x = x;
        x += col.width + gap;
    }
    Some((align, cols))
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
        let Some((align, cols)) = read(self.layout.screen, raw) else {
            return Ok(None);
        };
        let id = self.markers.len() + 1;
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
        let em = match size.as_str() {
            "tiny" => normal - 5,
            "scriptsize" => normal - 3,
            "footnotesize" => normal - 2,
            "small" => normal - 1,
            "normalsize" => normal,
            _ => super::font(&size).unwrap_or(normal as u8) as usize,
        };
        for col in cols {
            self.paragraph();
            self.emit(format!(
                r#"\tex_column(" {id} {align} {em} {} {}")"#,
                (col.x * 1000.).round() as u32,
                (col.width * 1000.).round() as u32
            ));
            self.paragraph();
            self.text.push_str(&format!("\\{size} "));
            self.render(col.body, depth + 1)?;
        }
        self.paragraph();
        self.emit(r#"\tex_column("")"#);
        self.paragraph();
        self.text.push_str(&format!("\\{size} "));
        Ok(Some(after))
    }
}
