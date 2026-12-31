//! Keep the author's Beamer theme declarations and list formatting.
use super::super::super::syntax::{document_commands, group, option};
use super::{BTreeMap, Correspondence, DiffOp, Leaf, Patch, Token};

// The printer puts a pause before an item on its own line. Match the
// author's item indentation or keep a compact list on a single line.
pub(super) fn item_pause(
    old: &[Token<'_>],
    reverse: &Correspondence<'_>,
    change: DiffOp,
) -> Option<Patch> {
    let before = change.old_range();
    let after = change.new_range();
    let add = match (&old[before.clone()], &reverse.new[after.clone()]) {
        ([], [p]) if p.value == r"\pause" => true,
        ([p], []) if p.value == r"\pause" => false,
        _ => return None,
    };
    let item = reverse.hits.get(before.end).copied().flatten()?;
    let next = reverse.raw[item];
    if next.math
        || next.value != r"\item"
        || old[before.end].value != next.value
        || reverse.new.get(after.end)?.value != next.value
    {
        return None;
    }
    let leaf = &reverse.leaves[next.leaf];
    let src = reverse.files.get(&leaf.path)?;
    let (start, end, text) = if add {
        let line = src[..next.offset]
            .rsplit_once('\n')
            .map_or(0, |(s, _)| s.len() + 1);
        let indent = &src[line..next.offset];
        let text = if indent.trim_matches([' ', '\t']).is_empty() && line >= leaf.start {
            let newline = if src[..line].ends_with("\r\n") {
                "\r\n"
            } else {
                "\n"
            };
            format!("\\pause{newline}{indent}")
        } else {
            "\\pause ".to_owned()
        };
        (next.offset, next.offset, text)
    } else {
        let pos = reverse.hits[before.start]?;
        let pause = reverse.raw[pos];
        if pos + 1 != item || pause.leaf != next.leaf || pause.value != r"\pause" {
            return None;
        }
        // Only take the whole line if nothing else is on it. A trailing
        // comment or an inline pause stays with the ordinary token edit.
        let start = src[..pause.offset].trim_end_matches([' ', '\t']).len();
        let rest = src[pause.end()..next.offset].trim_start_matches([' ', '\t']);
        let tail = rest
            .strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix('\n'))?;
        if start < leaf.start || start > 0 && !src[..start].ends_with('\n') {
            return None;
        }
        (start, next.offset - tail.len(), String::new())
    };
    Some(Patch {
        path: leaf.path.clone(),
        start,
        end,
        text,
    })
}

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

#[test]
fn editing_a_pause_keeps_item_spacing() -> anyhow::Result<()> {
    let shown = "\\item Red\n  \\item Blue";
    let stepped = "\\item Red\n  \\pause\n  \\item Blue";
    for (plain, pause) in [
        ("    \\item Red\n", "    \\pause\n"),
        ("\t\\item Red\r\n", "\t\\pause\r\n"),
        ("\\item Red ", "\\pause "),
        ("\\item Red % note\n", "    \\pause\n"),
    ] {
        let indent = match plain {
            _ if plain.ends_with(' ') => "",
            _ if plain.starts_with('\t') => "\t",
            _ => "    ",
        };
        let next = format!("{indent}\\item Blue");
        let first = format!("{plain}{next}");
        let second = format!("{plain}{pause}{next}");
        for (from, to, src, want) in [
            (shown, stepped, &first, &second),
            (stepped, shown, &second, &first),
        ] {
            let path = String::from("part.tex");
            let files = BTreeMap::from([(path.clone(), src.clone())]);
            let leaves = [Leaf {
                path,
                start: 0,
                end: src.len(),
            }];
            let patches =
                super::transfer(from, to, &files, &leaves, true, &serde_json::Value::Null)?;
            let mut actual = src.clone();
            for p in patches.into_iter().rev() {
                actual.replace_range(p.start..p.end, &p.text);
            }
            assert_eq!(&actual, want);
        }
    }
    Ok(())
}
