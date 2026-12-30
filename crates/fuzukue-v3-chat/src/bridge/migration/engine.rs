//! An explicit editor directive chooses a literal iftex branch before
//! resolving inputs. The original file and the inactive arm stay intact.
use super::syntax::{branch, command};
use std::collections::BTreeMap;

pub(super) fn program(preamble: &str) -> Option<String> {
    preamble
        .trim_start_matches('\u{feff}')
        .lines()
        .take(20)
        .find_map(|line| {
            let (key, value) = line
                .trim_start()
                .strip_prefix('%')?
                .trim()
                .split_once('=')?;
            let name = key.trim().strip_prefix('!')?.trim();
            (name.eq_ignore_ascii_case("TeX program")
                || name.eq_ignore_ascii_case("TeX TS-program"))
            .then(|| value.trim().to_ascii_lowercase())
        })
}

#[derive(Default)]
pub(super) struct Tests(BTreeMap<String, bool>);

impl Tests {
    pub fn read(source: &str) -> Self {
        let active: &[&str] = match program(source).as_deref() {
            Some("pdflatex" | "pdftex") => &["PDFTeX"],
            Some("xelatex" | "xetex") => &["XeTeX", "TUTeX"],
            Some("lualatex" | "luatex" | "luahbtex") => &["LuaTeX", "TUTeX"],
            Some("platex" | "ptex") => &["pTeX"],
            Some("uplatex" | "uptex") => &["pTeX", "upTeX"],
            _ => return Self::default(),
        };
        let mut tests = BTreeMap::new();
        for name in ["PDFTeX", "XeTeX", "LuaTeX", "TUTeX", "pTeX", "upTeX"] {
            let enabled = active.contains(&name);
            tests.insert(name.to_owned(), enabled);
            tests.insert(name.to_ascii_lowercase(), enabled);
        }
        Self(tests)
    }

    // \newif\if... defines a command, and \ifdefined\if... tests for a
    // control sequence. Neither evaluates that command as an engine test.
    pub fn operand<'s>(&mut self, name: &str, tail: &'s str) -> Option<&'s str> {
        if self.0.is_empty()
            || !matches!(
                name,
                "newif" | "ifdefined" | "string" | "meaning" | "noexpand"
            )
        {
            return None;
        }
        let (token, rest) = command(tail.trim_start())?;
        let key = token.strip_prefix("if")?;
        self.0.get(key)?;
        if name == "newif" {
            self.0.remove(key);
        }
        Some(rest)
    }

    // Return two suffixes of the same source, at the selected arm and
    // after \fi, with the length where the live arm stops. This lets the
    // book reader emit separate editable spans on each side of the test.
    pub fn select<'s>(&self, source: &'s str) -> Option<(&'s str, usize, &'s str)> {
        let (name, rest) = command(source)?;
        let enabled = self.0.get(name.strip_prefix("if")?)?;
        let (yes, no, after) = branch(rest, &self.0)?;
        if *enabled {
            Some((rest, rest.len() - yes.len(), after))
        } else if no.is_empty() {
            Some((after, after.len(), after))
        } else {
            let start = rest[yes.len()..].strip_prefix(r"\else")?;
            Some((start, start.len() - no.len(), after))
        }
    }
}

#[test]
fn only_literal_engine_directives_choose_a_branch() {
    for (directive, test, expected) in [
        ("uplatex", "pTeX", "A"),
        ("platex", "upTeX", "B"),
        ("pdflatex", "PDFTeX", "A"),
        ("xelatex", "xetex", "A"),
        ("lualatex", "LuaTeX", "A"),
        ("xelatex", "TUTeX", "A"),
        ("pdflatex", "TUTeX", "B"),
    ] {
        let flags = Tests::read(&format!("\u{feff}% !TEX TS-program = {directive}\r\n"));
        let src = format!(r"\if{test} A\else B\fi end");
        let (arm, len, end) = flags.select(&src).unwrap();
        assert_eq!(arm[..arm.len() - len].trim(), expected);
        assert_eq!(end, " end");
    }
    for comment in ["", "% !TeX root = xelatex", "% !TeX program = latexmk"] {
        assert!(Tests::read(comment)
            .select(r"\ifXeTeX A\else B\fi")
            .is_none());
    }
    let tests = Tests::read("% !TeX program = xelatex");
    assert!(tests.select(r"\ifXeTeX missing terminator").is_none());
    assert!(tests.select(r"\ifdraft A\else B\fi").is_none());
}
