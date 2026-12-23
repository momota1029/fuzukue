//! Keep the importer's label map for every row, then join the translated
//! ranges in a single editable Yumark alignment. Never split nested arrays,
//! grouped arguments or escaped control symbols on their own line breaks.
use super::{ams, command, group, strip_comments, Document, Result};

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

// A leading & on every row is one left-aligned column. Preserve that
// column inside delimiters without lifting its breaks into the outer align.
pub(super) fn single_column(s: &str) -> bool {
    let Some((body, _)) = super::environments::parts(s, "aligned") else {
        return false;
    };
    let body = super::option(body)
        .filter(|(pos, _)| matches!(pos.trim(), "t" | "c" | "b"))
        .map_or(body, |(_, rest)| rest);
    !body.contains(r"\begin{aligned}")
        && rows(body).is_some_and(|lines| {
            lines.len() > 1
                && lines.iter().all(|line| {
                    line.strip_prefix('&').is_some_and(|rest| {
                        !rest.trim().is_empty()
                            && !rest.contains('&')
                            && super::numbering::tag(rest).is_none()
                    })
                })
        })
}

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
                s = ams::after_break(s);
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
