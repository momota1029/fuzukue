//! AMS title declarations are collected before \maketitle. Keep their
//! arguments editable, including inline formulas and a second author.
use super::*;

pub(in super::super) fn author_line(authors: &[String]) -> Option<String> {
    let (last, rest) = authors.split_last()?;
    Some(match rest {
        [] => last.to_owned(),
        [first] => format!("{first} and {last}"),
        _ => format!("{}, and {last}", rest.join(", ")),
    })
}

/// Split only real author boundaries. A nested affiliation or an accent
/// cannot create an extra author, even if its argument contains \and.
pub(super) fn authors(mut s: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut start = s;
    while let Some(i) = s.find(['{', '\\']) {
        s = &s[i..];
        if s.starts_with('{') {
            s = group(s)?.1;
            continue;
        }
        let (key, tail) = command(s)?;
        if key == "and" {
            let part = start[..start.len() - s.len()].trim();
            if part.is_empty() || parts.len() >= 64 {
                return None;
            }
            parts.push(part);
            start = tail;
        }
        s = tail;
    }
    if parts.is_empty() || start.trim().is_empty() {
        return None;
    }
    parts.push(start.trim());
    Some(parts)
}

#[test]
fn affiliations_belong_to_their_own_authors() {
    assert_eq!(
        authors(r"A\thanks{A \and B} \and B\and C").unwrap(),
        [r"A\thanks{A \and B}", "B", "C"]
    );
    assert!(authors(r"An \android").is_none());
}

#[derive(Default)]
pub(super) struct Credits {
    authors: Vec<String>,
    short_title: Option<String>,
    short_authors: Vec<Option<String>>,
    subject: Option<(u16, String)>,
    keywords: Option<String>,
    thanks: Vec<String>,
    contacts: Vec<(&'static str, String)>,
}

impl Credits {
    pub(super) fn read<'a>(&mut self, cmd: &str, text: &'a str) -> Option<&'a str> {
        if !matches!(
            cmd,
            "thanks" | "address" | "email" | "keywords" | "subjclass"
        ) {
            return None;
        }
        let (opt, text) = option(text).unwrap_or(("", text));
        let (body, tail) = group(text)?;
        let body = strip_comments(body).trim().to_owned();
        match cmd {
            "thanks" => self.thanks.push(body),
            "address" | "email" => {
                let role = if cmd == "address" { "address" } else { "email" };
                let line = if opt.is_empty() {
                    body
                } else {
                    format!("({opt}) {body}")
                };
                self.contacts.push((role, line));
            }
            "keywords" => self.keywords = Some(body),
            "subjclass" => {
                let year = opt
                    .parse()
                    .ok()
                    .filter(|n| matches!(n, 1991 | 2000 | 2010 | 2020))
                    .unwrap_or(2020);
                self.subject = Some((year, body));
            }
            _ => unreachable!(),
        }
        Some(tail)
    }

    pub(super) fn running(&mut self, cmd: &str, args: &str) {
        let short = option(args).and_then(|(text, _)| short_text(text));
        match cmd {
            "title" => self.short_title = short,
            "author" => self.short_authors.push(short),
            _ => {}
        }
    }

    pub(super) fn front_name(&self, role: &str) -> String {
        let label = match role {
            "title" => self.short_title.clone(),
            "author" if !self.short_authors.is_empty() => self
                .short_authors
                .iter()
                .map(Option::as_deref)
                .collect::<Option<Vec<_>>>()
                .map(|v| v.join(", ")),
            _ => None,
        };
        if let Some(text) = label {
            format!(r#"{role}(short="{}")"#, verbatim::quoted(&text, false))
        } else {
            role.to_string()
        }
    }

    pub(super) fn author(&mut self, text: &str) {
        let clean = strip_comments(text);
        let mut name = clean.as_str();
        let mut rest = name;
        while !rest.is_empty() {
            if let Some((cmd, tail)) = command(rest) {
                if cmd == "and" {
                    let part = name[..name.len() - rest.len()].trim();
                    if !part.is_empty() {
                        self.authors.push(part.to_owned());
                    }
                    name = tail;
                }
                rest = tail;
            } else if let Some((_, tail)) = rest.starts_with('{').then(|| group(rest)).flatten() {
                rest = tail;
            } else {
                rest = &rest[rest.chars().next().unwrap().len_utf8()..];
            }
        }
        if !name.trim().is_empty() {
            self.authors.push(name.trim().to_owned());
        }
    }

    pub(super) fn authors(&self) -> Option<String> {
        author_line(&self.authors)
    }

    pub(super) fn separate_authors(&self) -> Option<Vec<String>> {
        // Short running heads and multiline names can belong to the whole
        // group. Keep those together until their boundaries are explicit.
        (self.authors.len() > 1
            && self.short_authors.iter().all(Option::is_none)
            && self.authors.iter().all(|a| !a.contains(r"\\")))
        .then(|| self.authors.clone())
    }

    pub(super) fn extract_thanks(&mut self, mut s: &str) -> String {
        let mut out = String::new();
        while !s.is_empty() {
            let n = if let Some((cmd, tail)) = command(s) {
                if cmd == "thanks" {
                    if let Some(rest) = self.read(cmd, tail) {
                        s = rest;
                        continue;
                    }
                }
                s.len() - tail.len()
            } else {
                s.chars().next().unwrap().len_utf8()
            };
            out.push_str(&s[..n]);
            s = &s[n..];
        }
        out
    }
}

// Running heads are short, unformatted text. An unsupported command
// keeps the normal title fallback rather than leaking TeX onto each page.
fn short_text(raw: &str) -> Option<String> {
    let line = strip_comments(raw);
    let mut s = line.trim();
    let mut out = String::new();
    while !s.is_empty() {
        if let Some((cmd, tail)) = command(s) {
            if let Some((letter, rest)) = accent(cmd, tail) {
                out.push(letter);
                s = rest;
            } else {
                out.push(match cmd {
                    "&" => '&',
                    "%" => '%',
                    "#" => '#',
                    " " => ' ',
                    _ => latin(cmd)?,
                });
                s = tail;
            }
        } else {
            let c = s.chars().next()?;
            match c {
                '$' | '_' | '^' => return None,
                '{' | '}' => (),
                '~' => out.push(' '),
                _ => out.push(c),
            }
            s = &s[c.len_utf8()..];
        }
    }
    let value = out.split_whitespace().collect::<Vec<_>>().join(" ");
    (!value.is_empty() && value.len() <= 512).then_some(value)
}

impl Document {
    pub(super) fn ams_credits(&mut self, depth: usize) -> Result<()> {
        let data = std::mem::take(&mut self.credits);
        let mut entries = Vec::new();
        if let Some(date) = self.metadata.get("date") {
            entries.push(("date".to_owned(), strip_comments(date)));
        }
        if let Some((year, subject)) = data.subject {
            let role = if year == 2020 {
                "subject".to_owned()
            } else {
                format!("subject(year={year})")
            };
            entries.push((role, subject));
        }
        if let Some(words) = data.keywords {
            entries.push(("keywords".to_owned(), words));
        }
        entries.extend(data.thanks.into_iter().map(|t| ("thanks".to_owned(), t)));
        entries.extend(data.contacts.into_iter().map(|(r, t)| (r.to_owned(), t)));
        for (role, text) in entries {
            let mut text = text.trim().replace(r"\\", " ").replace(['\r', '\n'], " ");
            if text.is_empty() {
                continue;
            }
            if !matches!(role.as_str(), "email" | "address")
                && !text.ends_with(['.', '!', '?', '。', '！', '？'])
            {
                text.push('.');
            }
            if role.starts_with("subject(") {
                self.paragraph();
                self.emit(format!("\\{role}{{"));
                self.render(&text, depth + 1)?;
                self.emit("}");
                self.paragraph();
            } else {
                self.front(&role, &text, depth)?;
            }
        }
        Ok(())
    }
}
