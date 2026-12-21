//! Literal examples are manuscript content. Keep them out of both the TeX
//! macro expander and the markup parser, including math inside examples.
use super::{command, group, Document};
use std::fmt::Write;

pub(super) fn quoted(line: &str, visible: bool) -> String {
    let mut text = String::new();
    for c in line.chars() {
        match c {
            ' ' if visible => text.push('␣'),
            '\t' => text.push_str("    "),
            '\\' => text.push_str(r"\\"),
            '"' | '%' | '$' | '\u{e000}' | '\u{e001}' => {
                let _ = write!(text, "\\u{{{:x}}}", c as u32);
            }
            c if c.is_control() => text.push(' '),
            _ => text.push(c),
        }
    }
    text
}

impl Document {
    pub(super) fn verbatim(&mut self, region: &str) -> Option<()> {
        let (cmd, t) = command(region)?;
        if cmd == "verb" {
            let raw = t.strip_prefix('*').unwrap_or(t);
            let c = raw.chars().next()?;
            let text = raw.strip_prefix(c)?.strip_suffix(c)?;
            if c.is_whitespace() || text.contains(['\r', '\n']) {
                return None;
            }
            self.emit(format!("\\tex_char(\"{}\")", quoted(text, raw != t)));
            return Some(());
        }
        if cmd != "begin" {
            return None;
        }
        let (name, t) = group(t)?;
        if !matches!(name, "verbatim" | "verbatim*" | "comment") {
            return None;
        }
        let text = t.strip_suffix(&format!("\\end{{{name}}}"))?;
        if name == "comment" {
            return Some(());
        }
        let text = text
            .strip_prefix("\r\n")
            .or_else(|| text.strip_prefix('\n'))
            .unwrap_or(text);
        self.paragraph();
        for line in text.lines() {
            let line = quoted(line, name == "verbatim*");
            self.emit(format!(
                "\\tex_code(\"{}\")",
                if line.is_empty() { " " } else { &line }
            ));
            self.paragraph();
        }
        Some(())
    }
}

#[test]
fn preserve_code_as_data() {
    let mut d = Document::default();
    d.verbatim(r#"\verb|"\evil;$%|"#).unwrap();
    assert_eq!(d.markers[0], r#"\tex_char("\u{22}\\evil;\u{24}\u{25}")"#);
    d.verbatim("\\begin{verbatim}\n\\a\n  \\b\n\\end{verbatim}")
        .unwrap();
    assert_eq!(d.markers[2], r#"\tex_code("  \\b")"#);
    assert!(d.verbatim(r"\verb!broken").is_none());
}
