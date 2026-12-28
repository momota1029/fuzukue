//! Recover literal front and back matter stored by card generators in
//! document hooks. Only recognize explicit AMS credits, a static abstract
//! or one literal input. Keep the body's origin and include checks intact.
use super::{command, declaration, group, opaque, skip_option};

fn skip(mut s: &str) -> &str {
    s = s.trim_start();
    while s.starts_with('%') {
        s = opaque(s).unwrap_or("").trim_start();
    }
    s
}

fn literal_input(s: &str) -> Option<&str> {
    let s = skip(s);
    let ("input", args) = command(s)? else {
        return None;
    };
    let (name, after) = group(args)?;
    (!name.is_empty() && !name.contains(['\\', '{', '}', '#', '%']) && skip(after).is_empty())
        .then(|| &s[..s.len() - after.len()])
}

// Validate the entire hook before taking a field from it. A conditional,
// declaration or unknown command can change the meaning of earlier fields.
fn front(source: &str) -> Option<(&str, Option<&str>)> {
    let mut body = source;
    loop {
        body = skip(body);
        if body.is_empty() {
            return Some((source, None));
        }
        let (cmd, t) = command(body)?;
        match cmd {
            "address" | "email" | "subjclass" | "keywords" | "thanks" => {
                body = group(skip_option(t))?.1
            }
            "begin" => {
                let ("abstract", inner) = group(t)? else {
                    return None;
                };
                let (_, tail) = inner.split_once(r"\end{abstract}")?;
                let credits = &source[..source.len() - body.len()];
                let text = &body[..body.len() - tail.len()];
                return skip(tail).is_empty().then_some((credits, Some(text)));
            }
            _ => return None,
        }
    }
}

fn summary(body: &str) -> Option<&str> {
    front(body)?.1
}

pub(in super::super) fn hook_credits(body: &str) -> Option<&str> {
    Some(front(body)?.0)
}

/// A begin-document hook runs after the last preamble assignment.
/// Copy the declarations into the class's existing metadata, never into
/// the body, so addresses and keywords keep their own roles and spelling.
pub(super) fn credits(body: &str, fields: &mut super::credits::Credits) {
    let Some(mut rest) = hook_credits(body) else {
        return;
    };
    while let Some((cmd, tail)) = command(skip(rest)) {
        let Some(after) = fields.read(cmd, tail) else {
            return;
        };
        rest = after;
    }
}

pub(in super::super) struct Hooked {
    pub text: String,
    // Only the unchanged interval between the two insertions has a
    // unique origin in the body of this file.
    pub body: std::ops::Range<usize>,
    pub original: usize,
}

pub(in super::super) fn document_hooks(source: &str) -> Option<Hooked> {
    if !source.contains(r"\begin{document}")
        || !(source.contains(r"\AtBeginDocument")
            || source.contains(r"\AtEndDocument")
            || source.contains(r"\maketitle}"))
    {
        return None;
    }
    let mut s = source;
    let mut alias = None;
    let mut start = None;
    let mut title = None;
    let mut end = None;
    loop {
        let i = s.find(['\\', '%', '{'])?;
        s = &s[i..];
        if let Some(t) = opaque(s) {
            s = t;
            continue;
        }
        if s.starts_with('{') {
            s = group(s)?.1;
            continue;
        }
        if let Some(d) = declaration(s) {
            if d.name == "maketitle" {
                title = None;
                if d.count == 0 && d.cmd == "renewcommand" {
                    let (cmd, tail) = command(skip(d.body))?;
                    if Some(cmd) == alias {
                        title = literal_input(tail).or_else(|| summary(tail));
                    }
                }
            }
            s = d.tail;
            continue;
        }
        let (cmd, t) = command(s)?;
        s = t;
        match cmd {
            "let" => {
                let (name, t) = command(skip(t))?;
                let (target, t) = command(skip(skip(t).trim_start_matches('=')))?;
                if target == "maketitle" {
                    alias = Some(name);
                } else if alias == Some(name) {
                    alias = None;
                }
                s = t;
            }
            "AtBeginDocument" | "AtEndDocument" => {
                let (body, t) = group(t)?;
                s = t;
                if cmd == "AtBeginDocument" {
                    if let Some(block) = summary(body) {
                        if start.replace(block).is_some() {
                            return None;
                        }
                    }
                } else if let Some(input) = literal_input(body) {
                    if end.replace(input).is_some() {
                        return None;
                    }
                }
            }
            "begin" => {
                let ("document", body) = group(t)? else {
                    return None;
                };
                s = body;
                break;
            }
            n if n.starts_with("if") => return None,
            _ => (),
        }
    }
    let mut out = String::new();
    if start.is_some() || title.is_some() {
        let ("maketitle", body) = command(skip(s))? else {
            return None;
        };
        if body.contains(r"\begin{abstract}") || (start.is_some() && title.is_some()) {
            return None;
        }
        out.push_str(&source[..source.len() - body.len()]);
        out.push('\n');
        out.push_str(start.or(title)?);
        out.push_str("\n\n");
        s = body;
    } else {
        end?;
        out.push_str(&source[..source.len() - s.len()]);
    }
    let first = out.len();
    let original = source.len() - s.len();
    let len;
    if let Some(input) = end {
        let (body, tail) = s.rsplit_once(r"\end{document}")?;
        if !skip(tail).is_empty() || s.contains(input) {
            return None;
        }
        len = body.len();
        out.push_str(body);
        out.push('\n');
        out.push_str(input);
        out.push('\n');
        out.push_str(r"\end{document}");
        out.push_str(tail);
    } else {
        len = s.len();
        out.push_str(s);
    }
    Some(Hooked {
        text: out,
        body: first..first + len,
        original,
    })
}

#[test]
fn conditional_and_partial_title_hooks_are_not_credits() {
    for source in [
        r"\keywords{Initial}\ifdraft\address{Only draft}\fi",
        r"\keywords{Initial}\unknown{Something}",
        r"\thanks{Initial}\begin{abstract}A\end{abstract}\ignored",
        r"\input{other}",
    ] {
        assert!(front(source).is_none(), "{source}");
    }
    assert_eq!(
        front(r"\address{Here}\keywords{Math}"),
        Some((r"\address{Here}\keywords{Math}", None))
    );
}

#[test]
fn title_and_document_hooks_are_literal_and_reachable() {
    let s = r"\let\orig\maketitle
    \renewcommand{\maketitle}{\orig\input{intro}}
    \AtEndDocument{\input{refs}}
    \begin{document}\maketitle Main.\end{document}";
    let out = document_hooks(s).unwrap();
    let body = out.text.split_once(r"\begin{document}").unwrap().1;
    assert_eq!(&out.text[out.body.clone()], " Main.");
    assert_eq!(&s[out.original..out.original + out.body.len()], " Main.");
    assert_eq!(
        body.split_whitespace().collect::<String>(),
        r"\maketitle\input{intro}Main.\input{refs}\end{document}"
    );
    assert!(document_hooks(&s.replace(r"\maketitle Main", "Main")).is_none());
    assert!(document_hooks(&s.replace(r"\input", r"\ignored\input")).is_none());
    assert!(document_hooks(&s.replace(r"\input", r"\input{\chosen}")).is_none());
    let a = r"\AtBeginDocument{%
    \subjclass[2020]{53C23}\begin{abstract}Real text\end{abstract}}
    \begin{document}\maketitle X.\end{document}";
    assert!(document_hooks(a)
        .unwrap()
        .text
        .contains("\\maketitle\n\\begin{abstract}Real text"));
}
