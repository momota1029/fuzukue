//! Read explicit amsrefs records into the manuscript's editable BibTeX
//! file. Accept the list only as a whole, retaining repeated person fields.
use super::{command, group, opaque};
use std::fmt::Write;

fn skip(mut s: &str) -> &str {
    s = s.trim_start();
    while s.starts_with('%') {
        s = opaque(s).unwrap_or("").trim_start();
    }
    s
}

fn environment<'s>(s: &'s str, cmd: &str, name: &str) -> Option<&'s str> {
    let (control, t) = command(skip(s))?;
    let (env, t) = group(t)?;
    (control == cmd && env == name).then_some(t)
}

fn record(db: &mut String, key: &str, kind: &str, mut body: &str) -> Option<()> {
    if key.is_empty()
        || key.len() > 256
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:/_-+".contains(&b))
        || kind.is_empty()
        || kind.len() > 48
        || !kind.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return None;
    }
    let mut fields: Vec<(&str, Vec<&str>)> = vec![];
    body = skip(body);
    while !body.is_empty() {
        let (field, t) = body.split_once('=')?;
        let (value, t) = group(t)?;
        let field = field.trim();
        if field.is_empty()
            || field.len() > 64
            || !field
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return None;
        }
        let field = match field {
            "date" if value.len() == 4 && value.bytes().all(|b| b.is_ascii_digit()) => "year",
            _ => field,
        };
        if let Some((_, values)) = fields
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case(field))
        {
            if !matches!(field, "author" | "editor" | "translator" | "isbn" | "issn") {
                return None;
            }
            values.push(value);
        } else {
            if fields.len() >= 256 {
                return None;
            }
            fields.push((field, vec![value]));
        }
        body = skip(t);
        if !body.is_empty() {
            body = skip(body.strip_prefix(',')?);
        }
    }
    if fields.is_empty() {
        return None;
    }
    writeln!(db, "@{kind}{{{key},").ok()?;
    for (name, values) in fields {
        let separator = if matches!(name, "isbn" | "issn") {
            ", "
        } else {
            " and "
        };
        writeln!(db, "  {name} = {{{}}},", values.join(separator)).ok()?;
    }
    db.push_str("}\n\n");
    Some(())
}

pub(super) fn list(s: &str) -> Option<(String, &str)> {
    let wrapper = environment(s, "begin", "bibdiv");
    let mut t = environment(wrapper.unwrap_or(s), "begin", "biblist")?;
    let mut db = String::new();
    let mut count = 0;
    loop {
        if let Some(end) = environment(t, "end", "biblist") {
            let tail = if wrapper.is_some() {
                environment(end, "end", "bibdiv")?
            } else {
                end
            };
            return (count > 0).then_some((db, tail));
        }
        let ("bib", args) = command(skip(t))? else {
            return None;
        };
        let (key, args) = group(args)?;
        let (kind, args) = group(args)?;
        let (body, after) = group(args)?;
        record(&mut db, key.trim(), kind.trim(), body)?;
        count += 1;
        if count > 4096 || db.len() > 4 * 1024 * 1024 {
            return None;
        }
        t = after;
    }
}

#[test]
fn parse_complete_lists_preserving_names_and_balanced_fields() {
    let s = r"\begin{bibdiv}
\begin{biblist}% Books
\bib{ab}{book}{author={One, A.}, author={Two, B.}, title={A {B}ook, part 1}, date={2010}, isbn={123}, isbn={456},}
\end{biblist}
\end{bibdiv}more";
    let (records, tail) = list(s).unwrap();
    assert_eq!(tail, "more");
    assert!(records.contains("isbn = {123, 456}"));
    assert!(records.contains("author = {One, A. and Two, B.}"));
    assert!(records.contains("title = {A {B}ook, part 1}") && records.contains("year = {2010}"));
    assert!(list(&s.replace("date=", "title=")).is_none());
    assert!(list(&s.replace(r"\end{biblist}", r"\unknown{x}\end{biblist}")).is_none());
}
