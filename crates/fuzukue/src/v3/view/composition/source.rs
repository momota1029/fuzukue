//! Inspect only the final, direct document call before the manuscript.
//! Keep the original text (including extra settings) for a one-range edit.
use std::collections::BTreeMap;
use std::ops::Range;
mod methods;
mod numbers;
pub(super) use methods::{engine, Method};
pub(super) use numbers::{Frame, Group, Number, Problem};

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Kind {
    Ams,
    Grid,
    Japanese,
}

struct Argument<'a> {
    start: usize,
    value: usize,
    raw: &'a str,
}

pub(super) struct Document<'a> {
    pub kind: Kind,
    pub arguments: usize,
    head: &'a str,
    call: &'a str,
    args: BTreeMap<&'a str, Argument<'a>>,
    last: usize,
}

pub(super) struct Edit {
    pub bytes: Range<usize>,
    pub text: String,
}

impl Edit {
    // A caret or selection in the manuscript must stay attached to its
    // original characters, even when they occupy multiple UTF-8 bytes.
    pub fn relocate(&self, previous: Range<usize>) -> Range<usize> {
        let step = |p: usize| {
            if p < self.bytes.start {
                p
            } else {
                self.bytes.start + self.text.len() + p.saturating_sub(self.bytes.end)
            }
        };
        step(previous.start)..step(previous.end)
    }
}

fn class(line: &str) -> Option<Kind> {
    let (name, _) = line.split_once('(')?;
    match name.trim_end() {
        "amsart" => Some(Kind::Ams),
        "article" | "write_japanese" => Some(Kind::Grid),
        "jsarticle" | "jsbook" | "jsreport" | "ltjsarticle" | "ltjsbook" | "ltjsreport"
        | "bxjsarticle" | "bxjsbook" | "bxjsreport" | "xearticle" => Some(Kind::Japanese),
        _ => None,
    }
}

fn parts(text: &str) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    let mut stack = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escape = false;
    for (i, ch) in text.char_indices() {
        if escape {
            escape = false;
        } else if quoted {
            escape = ch == '\\';
            quoted = ch != '"';
        } else {
            match ch {
                '"' => quoted = true,
                '-' if text[i..].starts_with("--") => return None,
                '/' if text[i..].starts_with("//") || text[i..].starts_with("/*") => return None,
                '(' => stack.push(')'),
                '[' => stack.push(']'),
                '{' => stack.push('}'),
                ')' | ']' | '}' if stack.pop()? != ch => return None,
                ',' if stack.is_empty() => {
                    out.push(text[start..i].trim());
                    start = i + 1;
                }
                _ => {}
            }
        }
    }
    if !quoted && stack.is_empty() {
        let tail = text[start..].trim();
        if !tail.is_empty() {
            out.push(tail)
        }
        Some(out)
    } else {
        None
    }
}

impl<'a> Document<'a> {
    pub fn read(head: &'a str) -> Option<Self> {
        let offset = |s: &str| s.as_ptr() as usize - head.as_ptr() as usize;
        let mut calls = head
            .trim_start_matches('\u{feff}')
            .lines()
            .filter_map(|s| class(s).map(|kind| (offset(s), kind)));
        let (start, kind) = calls.next()?;
        if calls.next().is_some() {
            return None;
        }
        let call = head[start..].trim_end();
        let inner = call.strip_suffix(')')?.split_once('(')?.1;
        let mut parts = parts(inner)?;
        let last = parts.pop()?;
        if !last
            .strip_prefix("manuscript::get(")?
            .strip_suffix(')')?
            .trim()
            .is_empty()
        {
            return None;
        }
        let mut args = BTreeMap::new();
        for part in parts {
            let (key, value) = part.split_once('=')?;
            let key = key.trim_end();
            let raw = value.trim_start();
            if key.is_empty()
                || !key.bytes().all(|c| c == b'_' || c.is_ascii_alphanumeric())
                || raw.is_empty()
                || raw.starts_with('=')
            {
                return None;
            }
            let arg = Argument {
                start: offset(part),
                value: offset(raw),
                raw,
            };
            if args.insert(key, arg).is_some() {
                return None;
            }
        }
        Some(Self {
            kind,
            arguments: offset(inner),
            head,
            call,
            args,
            last: offset(last),
        })
    }

    fn literal(&self, key: &str, default: &'static str) -> &'a str {
        self.args.get(key).map_or(default, |item| item.raw)
    }

    pub fn setting(&self, key: &str) -> Option<&'a str> {
        let (default, valid): (&str, fn(&str) -> bool) = match key {
            "layout" => (
                if self.kind == Kind::Ams {
                    r#""tex""#
                } else {
                    r#""yumark""#
                },
                |s| matches!(s, r#""tex""# | r#""yumark""#),
            ),
            "line_breaks" | "page_breaks" if self.kind != Kind::Japanese => (r#""auto""#, |s| {
                matches!(s, r#""tex""# | r#""yumark""# | r#""auto""#)
            }),
            "lmodern" if self.kind != Kind::Japanese => {
                ("false", |s| matches!(s, "true" | "false"))
            }
            "english" if self.kind == Kind::Grid => ("false", |s| matches!(s, "true" | "false")),
            "hyphen_limit" => ("-1", |s| {
                s.parse::<i32>().is_ok_and(|n| (-1..=10000).contains(&n))
            }),
            "broken_penalty" => {
                let default = match self.literal("hyphen_pages", "false") {
                    "true" => "0",
                    "false" => "10000",
                    _ => "",
                };
                (default, |s| {
                    s.parse::<i32>().is_ok_and(|n| (-9999..=10000).contains(&n))
                })
            }
            _ => return None,
        };
        let value = self.literal(key, default);
        valid(value).then_some(value)
    }

    pub fn change(&self, key: &str, value: &str) -> Option<Edit> {
        if self.setting(key)? == value {
            return None;
        }
        self.replace(key, value, true)
    }

    // A blank numeric field removes the named argument, leaving the
    // document class (or an explicit legacy flag) in charge of its value.
    fn replace(&self, key: &str, value: &str, toggle: bool) -> Option<Edit> {
        if let Some(arg) = self.args.get(key) {
            if value.is_empty() {
                let suffix = self.head[arg.value + arg.raw.len()..]
                    .trim_start()
                    .strip_prefix(',')?
                    .trim_start();
                return Some(Edit {
                    bytes: arg.start..self.head.len() - suffix.len(),
                    text: String::new(),
                });
            }
            return Some(Edit {
                bytes: arg.value..arg.value + arg.raw.len(),
                text: value.into(),
            });
        }
        if value.is_empty() {
            return None;
        }
        if toggle && key == "broken_penalty" {
            if let Some(arg) = self.args.get("hyphen_pages") {
                let end = arg.value + arg.raw.len();
                return Some(if matches!(value, "0" | "10000") {
                    Edit {
                        bytes: arg.value..end,
                        text: (value == "0").to_string(),
                    }
                } else {
                    Edit {
                        bytes: arg.start..end,
                        text: format!("{key}={value}"),
                    }
                });
            }
        }
        let prefix = &self.head[..self.last];
        let indent = prefix
            .rsplit_once('\n')
            .map(|(_, s)| s)
            .filter(|s| s.trim().is_empty());
        // Match the offline editor. Leave the author's existing
        // arguments in place, even if adding a key needs a new line.
        let newline = if self.head.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let argument = format!("{key}={value},");
        let wrap = indent.is_none() && self.call.encode_utf16().count() + argument.len() + 1 > 92;
        let (begin, text) = if wrap {
            (
                prefix.trim_end().len(),
                format!("{newline}    {argument}{newline}    "),
            )
        } else if let Some(spaces) = indent {
            (self.last, format!("{argument}{newline}{spaces}"))
        } else {
            (self.last, format!("{argument} "))
        };
        Some(Edit {
            bytes: begin..self.last,
            text,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(head: &str, key: &str, new: &str) -> String {
        let doc = Document::read(head).unwrap();
        let edit = doc.change(key, new).unwrap();
        let mut next = head.to_owned();
        next.replace_range(edit.bytes, &edit.text);
        assert_eq!(Document::read(&next).unwrap().setting(key), Some(new));
        next
    }

    #[test]
    fn preserve_explicit_calls_and_nested_arguments() {
        let src="\u{feff}use std::mark::typeset::*\r\n-- 見本\r\namsart(\r\n    size = 11,\r\n    balance=line_balance(hyphen=0, consecutive=2),\r\n    manuscript::get()\r\n)\r\n";
        let next = change(src, "line_breaks", r#""yumark""#);
        assert_eq!(
            next,
            src.replace(
                "    manuscript",
                "    line_breaks=\"yumark\",\r\n    manuscript"
            )
        );
        assert_eq!(
            change(&next, "line_breaks", r#""tex""#),
            next.replace("yumark", "tex")
        );
        let src = r#"write_japanese(running="字句--,\"(日本語)", manuscript::get())"#;
        let doc = Document::read(src).unwrap();
        assert_eq!(doc.kind, Kind::Grid);
        assert!(src[doc.arguments..].starts_with("running="));
        assert_eq!(doc.setting("layout"), Some(r#""yumark""#));
        assert_eq!(
            change(src, "lmodern", "true"),
            src.replace("manuscript", "lmodern=true, manuscript")
        );
    }

    #[test]
    fn new_options_continue_long_lines_and_reuse_the_indent() {
        let src = "use std::mark::jlreq::*\r\nwrite_japanese(running=\"日英の組版\", chars=35, leading=19, indent=2, manuscript::get())";
        let next = change(src, "hyphen_limit", "2");
        assert_eq!(
            next,
            src.replace(", manuscript", ",\r\n    hyphen_limit=2,\r\n    manuscript")
        );
        let next = change(&next, "lmodern", "true");
        assert!(next.ends_with("hyphen_limit=2,\r\n    lmodern=true,\r\n    manuscript::get())"));
    }

    #[test]
    fn an_explicit_penalty_overrides_the_flag_and_code_is_left_alone() {
        let raw =
            r#"jsarticle(hyphen_pages = true, left_head=custom("a,b", [1,2]), manuscript::get())"#;
        assert_eq!(Document::read(raw).unwrap().setting("page_breaks"), None);
        assert_eq!(
            change(raw, "broken_penalty", "10000"),
            raw.replace("true", "false")
        );
        let soft = change(raw, "broken_penalty", "250");
        assert_eq!(
            soft,
            raw.replace("hyphen_pages = true", "broken_penalty=250")
        );
        let raw = "ltjsbook(hyphen_pages=true, broken_penalty = 850, manuscript::get())";
        assert_eq!(change(raw, "broken_penalty", "0"), raw.replace("850", "0"));
        let dynamic =
            "amsart(line_breaks=prefer(lang), hyphen_limit=opts.limit, manuscript::get())";
        let doc = Document::read(dynamic).unwrap();
        assert!(doc.change("line_breaks", r#""tex""#).is_none());
        assert!(doc.change("hyphen_limit", "2").is_none());
        assert!(doc.change("page_breaks", r#""auto""#).is_none());
        assert!(doc.change("hyphen_limit_unknown", "2").is_none());
    }

    #[test]
    fn selection_moves_by_utf8_bytes_across_one_atomic_edit() {
        let raw = "amsart(page_breaks=\"tex\", manuscript::get())\n";
        let doc = Document::read(raw).unwrap();
        let edit = doc.change("page_breaks", r#""yumark""#).unwrap();
        let at = raw.len() + "\n...\n\n日本語".len();
        assert_eq!(edit.relocate(at..at + 3), at + 3..at + 6);
        assert_eq!(edit.relocate(0..0), 0..0);
        let start = edit.bytes.start;
        assert_eq!(edit.relocate(start..start + 1), start + 8..start + 8);
    }

    #[test]
    fn reject_incomplete_ambiguous_and_generated_documents() {
        for source in [
            "amsart(leading=12, -- test\nmanuscript::get())",
            "amsart(manuscript::get())\narticle(manuscript::get())",
            "amsart(x=(1, 2, manuscript::get())",
            "article(foo=1, foo=2, manuscript::get())",
            "article(body)",
            "run (article(manuscript::get()))",
            "slides(manuscript::get())",
            "use std::mark::*",
        ] {
            assert!(Document::read(source).is_none(), "{source}");
        }
    }
}
