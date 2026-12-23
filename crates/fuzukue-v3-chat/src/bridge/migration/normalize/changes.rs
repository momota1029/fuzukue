//! Keep both sides of a latexdiff manuscript. Resolve its structural
//! markers before scanning section titles, alignments and command arguments.
//! The generated preamble is never executed.
use super::{command, opaque};

const BEGIN: &str = "%DIF PREAMBLE EXTENSION ADDED BY LATEXDIFF";
const END: &str = "%DIF END PREAMBLE EXTENSION ADDED BY LATEXDIFF";

// A math diff can bisect a delimiter, exponent or alignment cell. Keeping
// the old and new tokens in the same equation can silently change a
// theorem. Build the two expressions before parsing either of them.
fn revisions(mut s: &str) -> Option<(String, String)> {
    let mut old = String::new();
    let mut new = String::new();
    let mut which = None;
    let mut removed = false;
    let mut added = false;
    let mut push = |text: &str, side: Option<bool>| {
        if side != Some(true) {
            old.push_str(text);
        }
        if side != Some(false) {
            new.push_str(text);
        }
    };
    while let Some(i) = s.find(['\\', '%']) {
        push(&s[..i], which);
        s = &s[i..];
        if let Some(rest) = opaque(s) {
            // Only recover literal delimiters and known math atoms.
            // Never reinstate commented-out labels, files or commands.
            if let Some(body) = s
                .strip_prefix("%DIFDELCMD < ")
                .and_then(|v| v.lines().next())
            {
                let atom = body.trim_end_matches('%').trim();
                if matches!(
                    atom,
                    "[" | "]"
                        | r"\coloneqq"
                        | r"\le"
                        | r"\ge"
                        | r"\qquad"
                        | r"\overset{\mathrm d}{\longrightarrow}"
                ) {
                    push(atom, Some(false));
                    push(" ", Some(false));
                    removed = true;
                }
            } else if !s.starts_with('%') {
                push(&s[..s.len() - rest.len()], which);
            }
            s = rest;
            continue;
        }
        let (name, tail) = command(s)?;
        let cmd = name.strip_suffix("FL").unwrap_or(name);
        match cmd {
            "DIFaddbegin" | "DIFdelbegin" => {
                let is_new = cmd == "DIFaddbegin";
                which = Some(is_new);
                added |= is_new;
                removed |= !is_new;
                s = tail.trim_start();
            }
            "DIFaddend" | "DIFdelend" => {
                which = None;
                s = tail.trim_start();
            }
            "DIFdel" | "DIFadd" => {
                let (part, rest) = super::group(tail)?;
                if part.contains(r"\DIF") {
                    return None;
                }
                let is_new = cmd == "DIFadd";
                added |= is_new;
                removed |= !is_new;
                push(part, Some(is_new));
                // A closing brace can be the only terminator of a control
                // word. A space here is ignored in math mode.
                if part.ends_with(|c: char| c.is_ascii_alphabetic()) {
                    push(" ", Some(is_new));
                }
                s = rest;
            }
            "label" | "tag" => return None,
            _ => {
                push(&s[..s.len() - tail.len()], which);
                s = tail;
            }
        }
    }
    push(s, which);
    if !added && !removed {
        return None;
    }
    if !added {
        new.clear();
    }
    if !removed {
        old.clear();
    }
    Some((old, new))
}

// latexdiff compensates a removed numbered heading with a generated
// counter decrement. An unnumbered heading preserves both the title
// and the counter seen by the next (surviving) section.
fn removed_heading<'a>(name: &str, tail: &'a str) -> Option<(String, &'a str)> {
    if !matches!(name, "section" | "subsection" | "subsubsection" | "chapter") {
        return None;
    }
    let (title, rest) = super::group(tail)?;
    let t = rest.trim_start().strip_prefix("%DIFAUXCMD")?.trim_start();
    let t = t.strip_prefix(r"\addtocounter")?;
    let (counter, t) = super::group(t)?;
    let (change, after) = super::group(t)?;
    if counter != name || change.trim() != "-1" || !after.trim_start().starts_with("%DIFAUXCMD") {
        return None;
    }
    let title = title.trim();
    let removed = if let Some(rest) = title.strip_prefix(r"\DIFdel") {
        let (body, end) = super::group(rest)?;
        if !end.trim().is_empty() {
            return None;
        }
        body
    } else {
        // A complex title is left as a whole commented TeX command.
        let title = title
            .strip_prefix("%DIFDELCMD < ")?
            .trim_end_matches('%')
            .trim();
        let t = title.strip_prefix(r"\texorpdfstring")?;
        let (body, t) = super::group(t)?;
        let (_, end) = super::group(t)?;
        if !end.trim().is_empty() {
            return None;
        }
        body
    };
    if removed.is_empty() || removed.contains(r"\DIF") {
        return None;
    }
    Some((
        format!("\\{name}*{{\\textcolor{{red}}{{{removed}}}}}"),
        after,
    ))
}

pub(super) fn read(source: &str) -> Option<String> {
    if !source
        .lines()
        .take(64)
        .any(|line| matches!(line.trim(), "%DIF LATEXDIFF DIFFERENCE FILE" | BEGIN))
    {
        return None;
    }
    let mut out = String::with_capacity(source.len());
    let mut s = source;
    while let Some(at) = s.find(['\\', '%', '$']) {
        out.push_str(&s[..at]);
        s = &s[at..];
        if let Some(t) = opaque(s) {
            if s.starts_with(BEGIN) {
                if let Some((generated, after)) = t.split_once(END) {
                    if generated
                        .lines()
                        .all(|line| line.trim().is_empty() || line.contains("%DIF PREAMBLE"))
                    {
                        s = after.split_once('\n').map_or("", |p| p.1);
                        continue;
                    }
                }
            }
            if !s.starts_with("%DIF") {
                out.push_str(&s[..s.len() - t.len()]);
            }
            s = t;
            continue;
        }
        if let Some((l, body, r, rest)) = super::math(s) {
            if matches!(l, r"\[" | r"\(" | "$" | "$$") && body.contains(r"\DIF") {
                if let Some((old, new)) = revisions(body) {
                    for (color, expr) in [("red", old), ("blue", new)] {
                        if !expr.trim().is_empty() {
                            out.push_str(&format!(r"\textcolor{{{color}}}{{{l}{expr}{r}}}"));
                        }
                    }
                    s = rest;
                    continue;
                }
            }
            // Always consume a whole span. Otherwise the closing $
            // of a clean formula can be mistaken for the next opener.
            if !body.contains(r"\DIF") {
                out.push_str(&s[..s.len() - rest.len()]);
                s = rest;
                continue;
            }
        }
        if let Some(after) = s.strip_prefix('$') {
            out.push('$');
            s = after;
            continue;
        }
        let Some((name, tail)) = command(s) else {
            break;
        };
        if let Some((heading, rest)) = removed_heading(name, tail) {
            out.push_str(&heading);
            s = rest;
            continue;
        }
        let kind = name.strip_suffix("FL").unwrap_or(name);
        match kind {
            "DIFadd" | "DIFaddtex" => out.push_str(r"\textcolor{blue}"),
            "DIFdel" | "DIFdeltex" => out.push_str(r"\textcolor{red}"),
            "DIFaddbegin" | "DIFaddend" | "DIFdelbegin" | "DIFdelend" | "DIFmodbegin"
            | "DIFmodend" => {
                s = tail.trim_start_matches([' ', '\t']);
                continue;
            }
            _ => out.push_str(&s[..s.len() - tail.len()]),
        }
        s = tail;
    }
    out.push_str(s);
    Some(out)
}

#[test]
fn diff_controls_are_local_to_marked_manuscripts() {
    let plain = r"\DIFadd{a}\verb|\DIFdel{x}|";
    assert!(read(plain).is_none());
    let t = format!(
        r"%DIF LATEXDIFF DIFFERENCE FILE
{BEGIN}
\providecommand{{\DIFadd}}[1]{{#1}} %DIF PREAMBLE
{END}
\DIFdelbeginFL \DIFdelFL{{old}}\DIFdelendFL %DIFDELCMD < ignored
{plain}"
    );
    assert_eq!(
        read(&t).unwrap(),
        r"\textcolor{red}{old}\textcolor{blue}{a}\verb|\DIFdel{x}|"
    );
}

#[test]
fn revised_exponents_do_not_attach_to_deleted_operands() {
    let s = read(
        r"%DIF LATEXDIFF DIFFERENCE FILE
\[q\DIFdelbegin \DIFdel{_{m,k}}\DIFdelend \DIFaddbegin \DIFadd{_n}\DIFaddend (x)\]",
    )
    .unwrap();
    assert_eq!(
        s,
        r"\textcolor{red}{\[q_{m,k}(x)\]}\textcolor{blue}{\[q_n (x)\]}"
    );
}

#[test]
fn a_removed_heading_does_not_step_the_live_section() {
    let input = r"%DIF LATEXDIFF DIFFERENCE FILE
\section{\DIFdel{Legacy}}%DIFAUXCMD
\addtocounter{section}{-1}%DIFAUXCMD
\section{Current}\label{sec:new}";
    let normalized = read(input).unwrap();
    assert!(
        normalized.contains(r"\section*{\textcolor{red}{Legacy}}"),
        "{normalized}"
    );
    assert!(!normalized.contains(r"\addtocounter"));
    assert!(normalized.contains(r"\section{Current}\label{sec:new}"));
    assert!(removed_heading("section", r"{\DIFdel{X}}\addtocounter{section}{-1}").is_none());
    assert!(removed_heading(
        "section",
        r"{\DIFdel{X}}%DIFAUXCMD
\addtocounter{equation}{-1}%DIFAUXCMD"
    )
    .is_none());
}
