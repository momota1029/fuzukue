//! A bounded scanner for TeX control sequences, groups and opaque regions.
//! It deliberately does not interpret category codes or execute definitions.
pub(super) fn command(s: &str) -> Option<(&str, &str)> {
    let tail = s.strip_prefix('\\')?;
    let n = tail
        .bytes()
        .take_while(|b| b.is_ascii_alphabetic() || *b == b'@')
        .count();
    Some(tail.split_at(if n == 0 {
        tail.chars().next()?.len_utf8()
    } else {
        n
    }))
}

// mathtools saves the two ordinary LaTeX definitions under these names.
// Only literal, paired restorations can stand for a document setting.
pub(super) const PLAIN_BRACES: [&str; 2] = [
    r"\let\underbrace\LaTeXunderbrace",
    r"\let\overbrace\LaTeXoverbrace",
];

pub(super) fn plain_brace(tail: &str) -> Option<(usize, &str)> {
    let (name, rest) = command(tail.trim_start())?;
    let rest = rest.trim_start();
    let (to, after) = command(rest.strip_prefix('=').unwrap_or(rest).trim_start())?;
    match (name, to) {
        ("underbrace", "LaTeXunderbrace") => Some((0, after)),
        ("overbrace", "LaTeXoverbrace") => Some((1, after)),
        _ => None,
    }
}

// A paired restoration is layout metadata. A partial switch, a local
// assignment or a custom binding must still shadow the math built-in.
pub(super) fn brace_restorations(s: &str) -> Option<[std::ops::Range<usize>; 2]> {
    if !s.contains(r"\LaTeXunderbrace") || !s.contains(r"\LaTeXoverbrace") {
        return None;
    }
    let mut plain = [None, None];
    let mut loaded = false;
    for (line, name, args) in document_commands(s) {
        match name {
            "begin" => break,
            "usepackage" | "RequirePackage" => {
                let (packages, _) = group(option(args).map_or(args, |(_, rest)| rest))?;
                loaded |= packages.split(',').any(|p| p.trim() == "mathtools");
            }
            "let"
                if matches!(
                    command(args.trim_start()),
                    Some(("overbrace" | "underbrace", _))
                ) =>
            {
                let (which, after) = plain_brace(args)?;
                if !loaded || plain[which].is_some() {
                    return None;
                }
                let start = line.as_ptr().addr() - s.as_ptr().addr();
                plain[which] = Some(start..start + line.len() - after.len());
            }
            _ => {}
        }
    }
    let [under, over] = plain;
    Some([under?, over?])
}

pub(super) fn opaque(s: &str) -> Option<&str> {
    if s.starts_with('%') {
        return Some(s.split_once('\n').map_or("", |(_, t)| t));
    }
    let (name, t) = command(s)?;
    if name == "verb" {
        let t = t.strip_prefix('*').unwrap_or(t);
        let mark = t.chars().next()?;
        return Some(t[mark.len_utf8()..].split_once(mark).map_or("", |(_, t)| t));
    }
    if name == "begin" {
        let (kind, t) = group(t)?;
        if matches!(
            kind,
            "verbatim"
                | "verbatim*"
                | "lstlisting"
                | "minted"
                | "comment"
                | "tikzpicture"
                | "filecontents"
                | "filecontents*"
        ) {
            return Some(
                t.split_once(&format!("\\end{{{kind}}}"))
                    .map_or("", |(_, t)| t),
            );
        }
    }
    None
}

fn balanced(s: &str, open: char, close: char) -> Option<(&str, &str)> {
    let mut s = s.trim_start();
    while let Some(comment) = s.strip_prefix('%') {
        s = comment.split_once('\n')?.1.trim_start();
    }
    let s = s.strip_prefix(open)?;
    let mut depth = 0usize;
    let mut braces = 0usize;
    let mut it = s.char_indices();
    while let Some((i, c)) = it.next() {
        if c == '\\' {
            it.next();
            continue;
        }
        if c == '%' {
            it.find(|(_, c)| *c == '\n');
            continue;
        }
        if open == '[' {
            if c == '{' {
                braces += 1;
            }
            if c == '}' {
                braces = braces.saturating_sub(1);
            }
            if braces > 0 {
                continue;
            }
        }
        if c == open {
            depth += 1;
        }
        if c == close {
            if depth == 0 {
                return Some((&s[..i], &s[i + 1..]));
            }
            depth -= 1;
        }
    }
    None
}
pub(super) fn group(s: &str) -> Option<(&str, &str)> {
    balanced(s, '{', '}')
}
pub(super) fn option(s: &str) -> Option<(&str, &str)> {
    balanced(s, '[', ']')
}
pub(super) fn parentheses(s: &str) -> Option<(&str, &str)> {
    balanced(s, '(', ')')
}
pub(super) fn arg(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.starts_with('{') {
        return group(s);
    }
    if let Some((_, t)) = command(s) {
        return Some((&s[..s.len() - t.len()], t));
    }
    Some(s.split_at(s.chars().next()?.len_utf8()))
}

// Use the same operator recognition on both sides of an ordinary
// sized fence. A declared command can include a required suffix.
pub(super) fn operator_tail<'a>(
    cmd: &str,
    tail: &'a str,
    declared: Option<&str>,
) -> Option<&'a str> {
    Some(match cmd {
        "operatorname" | "mathop" => group(skip_math_comments(tail.trim_start_matches('*')))?.1,
        "min" | "max" | "inf" | "sup" | "lim" | "liminf" | "limsup" | "injlim" | "projlim"
        | "varliminf" | "varlimsup" | "varinjlim" | "varprojlim" | "log" | "ln" | "exp" | "sin"
        | "cos" | "tan" | "cot" | "sec" | "csc" | "arcsin" | "arccos" | "arctan" | "sinh"
        | "cosh" | "tanh" | "coth" | "arg" | "deg" | "det" | "dim" | "ker" | "gcd" | "hom"
        | "Pr" | "sum" | "prod" | "coprod" | "int" | "intop" | "iint" | "iiint" | "oint"
        | "bigcap" | "bigcup" | "bigvee" | "bigwedge" | "bigoplus" | "bigotimes" | "bigodot"
        | "biguplus" | "bigsqcup" => tail,
        _ => tail.strip_prefix(declared?)?,
    })
}

// Sync reads the author's original file, including comments between
// the operator, its scripts and the size command.
fn skip_math_comments(s: &str) -> &str {
    let mut rest = s.trim_start();
    while let Some(comment) = rest.strip_prefix('%') {
        rest = comment.split_once('\n').map_or("", |(_, t)| t.trim_start());
    }
    rest
}

// In TeX, \min_i\big( has an Op–Ord thin space, but \min_i\bigl(
// has none. Track the exact input position past both possible scripts.
// Negative thin glue offsets the implicit space without changing atoms.
pub(super) fn sized_operand(cmd: &str, tail: &str, declared: Option<&str>) -> Option<usize> {
    let mut s = operator_tail(cmd, tail, declared)?;
    if let Some(("limits" | "nolimits" | "displaylimits", after)) = command(skip_math_comments(s)) {
        s = after;
    }
    for _ in 0..2 {
        let Some(script) = skip_math_comments(s).strip_prefix(['^', '_']) else {
            break;
        };
        s = arg(skip_math_comments(script))?.1;
    }
    if let Some(tail) = skip_math_comments(s).strip_prefix(r"\!") {
        s = tail;
    }
    let (size, after) = command(skip_math_comments(s))?;
    matches!(
        size.strip_suffix('l').unwrap_or(size),
        "big" | "Big" | "bigg" | "Bigg"
    )
    .then_some(after.len())
}

#[derive(Default)]
pub(super) struct HeadingMetadata<'s> {
    pub label: Option<(&'s str, &'s str)>,
    pub contents: Option<(&'s str, &'s str)>,
    pub contents_tail: Option<&'s str>,
    pub titles: Option<(Option<&'s str>, &'s str)>,
}

impl<'s> HeadingMetadata<'s> {
    // Only commands which neither print nor step a counter can stand
    // between a heading, its label and its explicit table of contents entry.
    fn advance(&mut self, tail: &'s str) -> Option<&'s str> {
        if let Some(comment) = tail.strip_prefix('%') {
            return Some(comment.split_once('\n')?.1);
        }
        let (cmd, t) = command(tail)?;
        Some(match cmd {
            "label" if self.label.is_none() => {
                let label = group(t)?;
                self.label = Some(label);
                label.1
            }
            "phantomsection" => t,
            "markboth" | "markright" => {
                let (even, rest) = if cmd == "markboth" {
                    let (left, rest) = group(t)?;
                    (Some(left), rest)
                } else {
                    (self.titles.and_then(|m| m.0), t)
                };
                let (odd, rest) = group(rest)?;
                self.titles = Some((even, odd));
                rest
            }
            "addcontentsline" if self.contents.is_none() => {
                let ("toc", t) = group(t)? else { return None };
                let (level, t) = group(t)?;
                let (title, t) = group(t)?;
                self.contents = Some((level, title));
                self.contents_tail = Some(t);
                t
            }
            _ => return None,
        })
    }

    pub fn matching_titles<'n>(&self, command: &str, name: &'n str) -> Option<(&'n str, &'s str)> {
        let (level, title) = self.contents?;
        let name = name
            .trim_start()
            .strip_prefix(r"\label")
            .and_then(group)
            .map_or(name, |(_, rest)| rest);
        (level == command && title.trim() == name.trim()).then_some((name.trim(), title.trim()))
    }
}

pub(super) fn heading_metadata(mut tail: &str) -> HeadingMetadata<'_> {
    let mut info = HeadingMetadata::default();
    for _ in 0..12 {
        let Some(rest) = info.advance(tail.trim_start()) else {
            break;
        };
        tail = rest;
    }
    info
}

// Commas and slashes in a braced label do not separate fields.
pub(super) fn fields(mut s: &str, delim: char) -> Option<Vec<&str>> {
    let mut result = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        if let Some(t) = rest.strip_prefix(delim) {
            result.push(s[..s.len() - rest.len()].trim());
            s = t;
            rest = t;
        } else if rest.starts_with('{') {
            rest = group(rest)?.1;
        } else if let Some((_, t)) = command(rest) {
            rest = t;
        } else {
            rest = &rest[rest.chars().next()?.len_utf8()..];
        }
    }
    result.push(s.trim());
    Some(result)
}

const MATH_DELIMITERS: &[(&str, &str)] = &[
    ("$$", "$$"),
    ("$", "$"),
    (r"\[", r"\]"),
    (r"\(", r"\)"),
    (r"\begin{math}", r"\end{math}"),
    (r"\begin{displaymath}", r"\end{displaymath}"),
    (r"\begin{equation}", r"\end{equation}"),
    (r"\begin{equation*}", r"\end{equation*}"),
    (r"\begin{align}", r"\end{align}"),
    (r"\begin{align*}", r"\end{align*}"),
    (r"\begin{alignat}", r"\end{alignat}"),
    (r"\begin{alignat*}", r"\end{alignat*}"),
    (r"\begin{flalign}", r"\end{flalign}"),
    (r"\begin{flalign*}", r"\end{flalign*}"),
    (r"\begin{multline}", r"\end{multline}"),
    (r"\begin{multline*}", r"\end{multline*}"),
    (r"\begin{eqnarray}", r"\end{eqnarray}"),
    (r"\begin{eqnarray*}", r"\end{eqnarray*}"),
    (r"\begin{gather}", r"\end{gather}"),
    (r"\begin{gather*}", r"\end{gather*}"),
];

// Preserve a requested word space at the edge of a block where the
// draft reader is about to strip ordinary source indentation.
pub(super) fn control_space(before: &str, after: &str) -> char {
    let before = before.trim_end_matches([' ', '\t', '\r', '\n']);
    let after = after.trim_start_matches([' ', '\t', '\r', '\n']);
    if MATH_DELIMITERS.iter().any(|&(l, r)| {
        !matches!(l, "$" | r"\(" | r"\begin{math}") && (before.ends_with(r) || after.starts_with(l))
    }) {
        '\u{a0}'
    } else {
        ' '
    }
}

pub(super) fn math(s: &str) -> Option<(&str, &str, &str, &str)> {
    let &(left, right) = MATH_DELIMITERS.iter().find(|(l, _)| s.starts_with(l))?;
    let inner = &s[left.len()..];
    let mut it = inner.char_indices();
    let mut depth = 0usize;
    while let Some((i, c)) = it.next() {
        if depth == 0 && inner[i..].starts_with(right) {
            return Some((left, &inner[..i], right, &inner[i + right.len()..]));
        }
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            '\\' => {
                it.next();
            }
            '%' => {
                it.find(|(_, c)| *c == '\n');
            }
            _ => {}
        }
    }
    None
}

/// Preamble declarations outside groups and environments. Return original
/// slices (including the command, name, and arguments) so import and sync
/// agree about which declaration is live. A branch may end before EOF.
pub(super) fn document_commands(s: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    document_commands_excluding(s, &[])
}

/// Only the caller that knows the engine may rule out an engine branch.
/// The same names must be visible to branch() when conditionals nest.
pub(super) fn document_commands_excluding<'a>(
    mut s: &'a str,
    disabled: &[&str],
) -> impl Iterator<Item = (&'a str, &'a str, &'a str)> {
    let mut resume = Vec::new();
    let mut depth = 0usize;
    // A locally redefined test is dynamic again, even with the same name.
    let mut flags = std::collections::BTreeMap::new();
    for &key in disabled {
        flags.insert(key.to_owned(), true);
    }
    std::iter::from_fn(move || loop {
        let Some(i) = s.find(['\\', '{', '%']) else {
            s = resume.pop()?;
            continue;
        };
        s = &s[i..];
        if let Some(rest) = opaque(s) {
            s = rest;
            continue;
        }
        if s.starts_with('{') {
            s = group(s)?.1;
            continue;
        }
        let original = s;
        let (name, tail) = command(s)?;
        s = tail;
        match name {
            "newif" => {
                let (key, rest) = command(tail.trim_start())?;
                flags.insert(key.strip_prefix("if")?.to_owned(), false);
                s = rest;
            }
            "iftrue" | "iffalse" | "ifdefined" | "ifnum" | "ifx" | "ifdim" | "if" => {
                if resume.len() >= 32 {
                    return None;
                }
                let (yes, no, rest) = branch(s, &flags)?;
                // A dynamic test is not evaluated here. Neither branch is
                // a safe place to edit a document-wide default.
                match name {
                    "iftrue" | "iffalse" => {
                        resume.push(rest);
                        s = if name == "iftrue" { yes } else { no };
                    }
                    _ => s = rest,
                }
            }
            _ if name
                .strip_prefix("if")
                .is_some_and(|key| flags.contains_key(key)) =>
            {
                let (_, no, rest) = branch(s, &flags)?;
                let inactive = flags[name.strip_prefix("if")?];
                if inactive {
                    if resume.len() >= 32 {
                        return None;
                    }
                    resume.push(rest);
                    s = no;
                } else {
                    s = rest;
                }
            }
            "begin" if depth == 0 && group(tail)?.0 == "document" => {
                s = "";
                resume.clear();
                return Some((original, name, tail));
            }
            "begin" | "begingroup" | "bgroup" => depth += 1,
            "end" | "endgroup" | "egroup" => depth = depth.checked_sub(1)?,
            _ if depth == 0 => {
                // The target of an unbraced definition is not an invocation.
                if matches!(
                    name,
                    "newcommand" | "renewcommand" | "providecommand" | "def" | "gdef" | "edef"
                ) {
                    if let Some((_, rest)) =
                        command(tail.trim_start().trim_start_matches('*').trim_start())
                    {
                        s = rest;
                    }
                }
                return Some((original, name, tail));
            }
            _ => {}
        }
    })
}

/// Literal \newif conditionals in split Beamer appendices.
pub(super) fn branch<'a>(
    source: &'a str,
    known: &std::collections::BTreeMap<String, bool>,
) -> Option<(&'a str, &'a str, &'a str)> {
    let mut rest = source;
    let mut alternate = None;
    let mut depth = 0;
    while !rest.is_empty() {
        if let Some(t) = opaque(rest) {
            rest = t;
            continue;
        }
        if let Some((name, t)) = command(rest) {
            let prefix = &source[..source.len() - rest.len()];
            match name {
                "else" if depth == 0 => alternate = Some((prefix, t)),
                "fi" if depth == 0 => {
                    return Some(match alternate {
                        Some((yes, no)) => (yes, &no[..no.len() - rest.len()], t),
                        None => (prefix, "", t),
                    })
                }
                "fi" => depth -= 1,
                _ if matches!(
                    name,
                    "iftrue" | "iffalse" | "ifdefined" | "ifnum" | "ifx" | "ifdim" | "if"
                ) || name
                    .strip_prefix("if")
                    .is_some_and(|key| known.contains_key(key)) =>
                {
                    depth += 1
                }
                _ => (),
            }
            rest = t;
        } else {
            rest = &rest[rest.chars().next()?.len_utf8()..];
        }
    }
    None
}

/// Split top-level rows without cutting shortstack, braced labels or inline math.
pub(super) fn table_rows(s: &str) -> Vec<String> {
    table_entries(s).into_iter().map(|(text, _)| text).collect()
}

pub(super) fn table_entries(s: &str) -> Vec<(String, Option<&str>)> {
    let mut rows = Vec::new();
    let mut row = String::new();
    for (raw, end, gap) in table_fields(s) {
        row.push_str(raw);
        if end {
            rows.push((std::mem::take(&mut row), gap));
        } else {
            row.push_str("　│　");
        }
    }
    rows
}

/// Share the same field boundaries with sync, which needs original
/// slices for byte offsets. Include the final, possibly empty, field.
pub(super) fn table_fields(mut s: &str) -> impl Iterator<Item = (&str, bool, Option<&str>)> {
    let mut done = false;
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let start = s;
        while !s.is_empty() {
            if let Some(tail) = s.strip_prefix('&') {
                let raw = &start[..start.len() - s.len()];
                s = tail;
                return Some((raw, false, None));
            }
            if let Some(tail) = opaque(s)
                .or_else(|| s.starts_with('{').then(|| group(s)).flatten().map(|v| v.1))
                .or_else(|| math(s).map(|v| v.3))
            {
                s = tail;
            } else if let Some((name, t)) = command(s) {
                if matches!(name, "\\" | "tabularnewline") {
                    let raw = &start[..start.len() - s.len()];
                    let gap = option(t);
                    s = gap.map_or(t, |p| p.1);
                    return Some((raw, true, gap.map(|p| p.0)));
                }
                s = t;
            } else {
                s = &s[s.chars().next()?.len_utf8()..];
            }
        }
        done = true;
        Some((start, true, None))
    })
}
