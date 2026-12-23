//! Keep the importer's label map for every row, then join the translated
//! ranges in a single editable Yumark alignment. Never split nested arrays,
//! grouped arguments or escaped control symbols on their own line breaks.
use super::{command, group, option, strip_comments, Document, Result};

pub(super) fn rows(mut s: &str) -> Option<Vec<&str>> {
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
                s = option(s).map_or(s, |(_, t)| t);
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

impl Document {
    pub(super) fn alignment(&mut self, kind: &str, body: &str) -> Result<bool> {
        let clean = strip_comments(body);
        let Some(lines) = rows(&clean).filter(|v| !v.is_empty()) else {
            return Ok(false);
        };
        if lines.iter().any(|s| s.matches(r"\label{").count() > 1) {
            return Ok(false);
        }
        self.paragraph();
        let lines_count = lines.len();
        if !self.slides {
            self.emit("\\align{\n\n");
        }
        for line in lines {
            self.paragraph();
            let hidden =
                (kind.contains('*') || line.contains(r"\notag") || line.contains(r"\nonumber"))
                    && super::numbering::tag(line).is_none();
            if hidden {
                self.formula(r"\[", line, r"\]")?;
            } else {
                self.formula(r"\begin{equation}", line, r"\end{equation}")?;
            }
            self.paragraph();
        }
        if self.slides {
            // Every numbered row needs its own editable display and target
            // in a frame, even when only one row has an explicit label.
            if lines_count > 1 {
                self.notes
                    .insert("スライドの番号付き数式を行ごとに分割。列の位置を確認".into());
            }
        } else {
            self.emit("}\n\n");
        }
        self.paragraph();
        Ok(true)
    }
}

#[cfg(test)]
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
