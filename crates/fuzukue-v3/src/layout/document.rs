//! Parse the final writer call shared by the document settings panel and TeX sync.
//! Byte offsets are relative to the original header, including its BOM and whitespace.
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Ams,
    Grid,
    Japanese,
}

pub struct Argument<'a> {
    pub start: usize,
    pub value: usize,
    pub raw: &'a str,
}

pub struct Call<'a> {
    pub kind: Kind,
    pub arguments: usize,
    pub start: usize,
    pub head: &'a str,
    pub call: &'a str,
    pub args: BTreeMap<&'a str, Argument<'a>>,
    pub last: usize,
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

// The grid writer and article.cls deliberately share a public name.
// Resolve only direct imports before the call. A comment or a name in
// the manuscript must never enable controls from the other template.
fn imports_article(head: &str, module: &str) -> bool {
    head.trim_start_matches('\u{feff}').lines().any(|line| {
        let Some(names) = line
            .trim()
            .strip_prefix("use std::mark::")
            .and_then(|s| s.strip_prefix(module))
            .and_then(|s| s.strip_prefix("::"))
        else {
            return false;
        };
        let list = names
            .strip_prefix('{')
            .and_then(|s| s.strip_suffix('}'))
            .unwrap_or(names);
        list.split(',').any(|s| matches!(s.trim(), "*" | "article"))
    })
}

pub fn parts(text: &str) -> Option<Vec<&str>> {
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

impl<'a> Call<'a> {
    pub fn read(head: &'a str) -> Option<Self> {
        let offset = |s: &str| s.as_ptr() as usize - head.as_ptr() as usize;
        let mut calls = head
            .trim_start_matches('\u{feff}')
            .lines()
            .filter_map(|s| class(s).map(|kind| (offset(s), kind)));
        let (start, mut kind) = calls.next()?;
        if calls.next().is_some() {
            return None;
        }
        let call = head[start..].trim_end();
        if call.starts_with("article") && imports_article(&head[..start], "js") {
            if imports_article(&head[..start], "article") {
                return None;
            }
            kind = Kind::Japanese;
        }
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
            start,
            kind,
            arguments: offset(inner),
            head,
            call,
            args,
            last: offset(last),
        })
    }

    pub fn latin_article(&self) -> bool {
        self.kind == Kind::Japanese && self.call.starts_with("article")
    }
}
