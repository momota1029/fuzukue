//! Project the stock Beamer math switch directly from the generated
//! header. Printing the two decks can change the representation of every
//! frame, even when the only edit is to the math font.
use super::super::super::syntax::{document_commands, group, option};
use super::{BTreeMap, Leaf, Patch};

// The native theme generator emits a single-line slide_font immediately
// before manuscript::get(). All other settings must remain byte-identical.
fn without_sans(head: &str) -> Option<String> {
    let (prefix, last) = head.rsplit_once("\n    font = slide_font(")?;
    let (_, settings) = prefix.rsplit_once("\nbeamer(\n")?;
    if !settings
        .lines()
        .any(|line| matches!(line, "    classic = true," | "    theme = \"Boadilla\","))
    {
        return None;
    }
    let (args, end) = last.split_once("),\n    manuscript::get()")?;
    let font = if args == r#"math = "sansmath""# {
        String::new()
    } else {
        let keep = args.strip_suffix(r#", math = "sansmath""#)?;
        if !keep.starts_with("japanese = \"") || keep.contains('\n') {
            return None;
        }
        format!("\n    font = slide_font({keep}),")
    };
    Some(format!("{prefix}{font}\n    manuscript::get(){end}"))
}

fn change<'a>(before: &'a str, after: &'a str) -> Option<(&'a str, &'a str, bool)> {
    let (old, _) = before.split_once("\n...\n")?;
    let (new, body) = after.split_once("\n...\n")?;
    if old == new {
        return None;
    }
    let serif = without_sans(old).as_deref() == Some(new);
    (serif || without_sans(new).as_deref() == Some(old)).then_some((old, body, serif))
}

pub(in super::super) fn changed(before: &str, after: &str) -> bool {
    change(before, after).is_some()
}

fn switch(input: &str, entry: &str, serif: bool) -> Option<Patch> {
    let offset = |s: &str| s.as_ptr().addr() - input.as_ptr().addr();
    let mut beamer = false;
    let mut theme = None;
    let mut document = None;
    for (line, cmd, tail) in document_commands(input) {
        match cmd {
            "documentclass" => {
                let (opts, tail) = option(tail).unwrap_or(("", tail));
                if beamer
                    || group(tail)?.0 != "beamer"
                    || opts
                        .split(',')
                        .any(|key| matches!(key.trim(), "professionalfont" | "mathserif" | "serif"))
                {
                    return None;
                }
                beamer = true;
            }
            "setmathfont" | "beamer@suppressreplacementstrue" => return None,
            "usefonttheme" => {
                let (opts, tail) = option(tail)?;
                let (name, rest) = group(tail)?;
                let start = offset(line);
                let end = offset(rest);
                if theme.is_some()
                    || opts.trim() != "onlymath"
                    || name.trim() != "serif"
                    || input[start..end].contains('%')
                {
                    return None;
                }
                theme = Some((start, end));
            }
            "begin" if beamer && group(tail)?.0 == "document" => {
                document = Some(offset(line));
                break;
            }
            _ => {}
        }
    }
    let at = document?;
    let line_start = |at| input[..at].trim_end_matches([' ', '\t']).len();
    let (start, end, text) = match (serif, theme) {
        (true, None) => {
            let newline = if input.contains("\r\n") { "\r\n" } else { "\n" };
            let start = line_start(at);
            let (at, gap) = if input[..start].ends_with('\n') {
                (start, "")
            } else {
                (at, newline)
            };
            (
                at,
                at,
                format!("{gap}\\usefonttheme[onlymath]{{serif}}{newline}"),
            )
        }
        (false, Some((start, end))) => {
            // Consume a line ending only on a standalone declaration.
            let left = line_start(start);
            let right = input[end..].trim_start_matches([' ', '\t', '\r']);
            if input[..left].ends_with('\n') && right.starts_with('\n') {
                (left, offset(right) + 1, String::new())
            } else {
                (start, end, String::new())
            }
        }
        _ => return None,
    };
    Some(Patch {
        path: entry.into(),
        start,
        end,
        text,
    })
}

pub(super) fn project(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    entry: &str,
) -> Option<(String, Vec<Patch>)> {
    let (old, body, serif) = change(before, after)?;
    let edit = switch(files.get(entry)?, entry, serif)?;
    if !leaves
        .iter()
        .any(|s| s.path == entry && s.start <= edit.start && edit.end <= s.end)
    {
        return None;
    }
    Some((format!("{old}\n...\n{body}"), vec![edit]))
}

#[test]
fn only_literal_math_themes_can_be_removed() {
    let patch = |s: &str, serif| {
        let mut doc = format!("\\documentclass{{beamer}}\r\n{s}\r\n  \\begin{{document}}");
        let p = switch(&doc, "main.tex", serif)?;
        doc.replace_range(p.start..p.end, &p.text);
        Some(doc)
    };
    let hidden = "% \\usefonttheme[onlymath]{serif}\r\n\\def\\mock{\\usefonttheme{serif}}";
    let expected = format!("\\documentclass{{beamer}}\r\n{hidden}\r\n\\usefonttheme[onlymath]{{serif}}\r\n  \\begin{{document}}");
    assert_eq!(patch(hidden, true), Some(expected));
    assert_eq!(
        patch("  \\usefonttheme [onlymath] {serif} % Author", false).unwrap(),
        "\\documentclass{beamer}\r\n   % Author\r\n  \\begin{document}"
    );
    for unsupported in [
        hidden,
        r"\usefonttheme{serif}",
        r"\usefonttheme{professionalfonts}",
        r"\usefonttheme[onlymath,onlylarge]{serif}",
        r"\usefonttheme[onlymath]{serif}\usefonttheme[onlymath]{serif}",
        "\\usefonttheme[onlymath]% keep\r\n{serif}",
    ] {
        assert!(patch(unsupported, false).is_none(), "{unsupported}");
    }
}
