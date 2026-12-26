//! Resolve forward references to a labelled figure/table caption by
//! document order. Only index simple floats in article-like classes.
use super::{command, group, opaque, option, skip_option, Document};
use std::collections::BTreeMap;
#[derive(Default)]
pub(super) struct Captions {
    labels: BTreeMap<String, Option<(String, String)>>,
    pub(super) live: bool,
}

fn roman(mut n: usize) -> String {
    let mut out = String::new();
    for (size, symbol) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while n >= size {
            out.push_str(symbol);
            n -= size;
        }
    }
    out
}

// TeX attaches a label to the current caption, whether the label is
// inside its argument or follows it. Keep the surrounding prose intact.
pub(super) fn split<'a, 'b>(caption: &'a str, after: &'b str) -> Option<(&'a str, String, &'b str)>
where
    'b: 'a,
{
    for (at, t) in caption.match_indices(r"\label") {
        if caption[..at]
            .bytes()
            .rev()
            .take_while(|&b| b == b'\\')
            .count()
            % 2
            == 1
        {
            continue;
        }
        if let Some((key, rest)) = group(&caption[at + t.len()..]) {
            return Some((key, format!("{}{rest}", &caption[..at]), after));
        }
    }
    let (key, tail) = group(after.trim_start().strip_prefix(r"\label")?)?;
    Some((key, caption.to_owned(), tail))
}

impl Captions {
    pub(super) fn read(mut s: &str, roman_tables: bool) -> Self {
        let mut result = Self {
            live: !roman_tables,
            ..Self::default()
        };
        let mut active = None;
        let mut counts = [0, 0];
        while !s.is_empty() {
            if let Some(t) = opaque(s) {
                s = t;
                continue;
            }
            let Some((cmd, t)) = command(s) else {
                s = &s[s.chars().next().unwrap().len_utf8()..];
                continue;
            };
            s = t;
            if matches!(cmd, "begin" | "end") {
                if let Some((env, t)) = group(s) {
                    if matches!(env, "figure" | "figure*" | "table" | "table*") {
                        active = (cmd == "begin").then_some(env.starts_with("table"));
                    }
                    s = t;
                }
                continue;
            }
            let Some(table) = active else { continue };
            if cmd != "caption" {
                continue;
            }
            let Some((caption, after)) = group(skip_option(s)) else {
                continue;
            };
            s = after;
            let n = &mut counts[usize::from(table)];
            *n += 1;
            let Some((key, _, _)) = split(caption, after) else {
                continue;
            };
            let name = if table {
                "Table"
            } else if roman_tables {
                "Fig."
            } else {
                "Figure"
            };
            let number = if table && roman_tables {
                roman(*n)
            } else {
                n.to_string()
            };
            result
                .labels
                .entry(key.to_owned())
                .and_modify(|v| *v = None)
                .or_insert(Some((name.into(), number)));
        }
        result
    }
    pub(super) fn get(&self, key: &str) -> Option<&(String, String)> {
        self.labels.get(key)?.as_ref()
    }
}

// Only accept the standard placement letters, an optional override
// and the fixed placement provided by float.sty. Never splice an
// arbitrary optional argument into either generated language.
fn placement(s: &str) -> Option<String> {
    let value: String = s.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    (value.is_empty()
        || value == "H"
        || value.bytes().all(|c| b"htbp!".contains(&c)) && value.bytes().any(|c| c != b'!'))
    .then_some(value)
}

impl Document {
    pub(super) fn paragraph_group(
        &mut self,
        kind: &str,
        inside: &str,
        depth: usize,
    ) -> anyhow::Result<()> {
        let saved = self.caption_env;
        let previous = self.body_face;
        let centered = self.table.centered;
        let mut body = inside.trim_start();
        self.paragraph();
        if kind == "samepage" {
            self.emit("\\group_block(\"same\"){\n\n");
        } else {
            let (settings, after) = option(body).unwrap_or(("", body));
            let table = kind.starts_with("table");
            self.caption_env = Some(table);
            let mut args = Vec::new();
            match placement(settings) {
                Some(value) if !value.is_empty() => args.push(format!("place=\"{value}\"")),
                None => {
                    self.notes.insert("図表の独自の配置指定を省略".into());
                }
                _ => {}
            }
            body = after.trim_start();
            if let Some(("centering", rest)) = command(body) {
                body = rest.trim_start();
                self.table.centered = true;
            } else {
                args.push("centered=false".into());
            }
            if kind.ends_with('*') {
                args.push("wide=true".into());
            }
            let name = if table { "table_block" } else { "figure_block" };
            let options = if args.is_empty() {
                String::new()
            } else {
                format!("({})", args.join(", "))
            };
            self.emit(format!("\\{name}{options}{{\n\n"));
            self.notes
                .insert("PDF プレビューでは図表を本文中に配置".into());
        }
        self.render(body.trim(), depth + 1)?;
        self.paragraph();
        self.emit("}");
        self.paragraph();
        self.caption_env = saved;
        self.table.centered = centered;
        if self.body_face != previous {
            self.set_body_face(previous);
        }
        Ok(())
    }
}

#[test]
fn placement_is_limited_to_latex_float_specifiers() {
    for (raw, expected) in [("", ""), ("h ! t b p", "h!tbp"), ("H", "H"), ("t", "t")] {
        assert_eq!(placement(raw).as_deref(), Some(expected));
    }
    for raw in [r"\foo", r#"h"]"#, "!!", "Ht", "top", "h,p"] {
        assert_eq!(placement(raw), None);
    }
}

#[test]
fn floats_skip_verbs_and_ambiguous_keys() {
    let refs = Captions::read(
        r"\verb|\begin{table}\caption{bad}|\begin{table*}\caption{\label{a}A}\end{table*}
    \begin{table}\caption{B}\label{b}\end{table}
    \begin{figure}\caption{A\label{inner}}\caption{\label{c}C}\caption{\label{c}D}\end{figure}",
        true,
    );
    assert_eq!(refs.get("a").unwrap().1, "I");
    assert_eq!(refs.get("b").unwrap().1, "II");
    assert!(refs.get("c").is_none());
    assert_eq!(refs.get("inner").unwrap().1, "1");
    assert_eq!(
        split(r"A\label{inner} B", "rest"),
        Some(("inner", "A B".into(), "rest"))
    );
    assert_eq!(split("X", r" \label{y}."), Some(("y", "X".into(), ".")));
    assert!(split(r"X\\label{z}", "").is_none());
}
