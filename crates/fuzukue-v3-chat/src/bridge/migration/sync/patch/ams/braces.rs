//! Switching the AMS brace spacing must not discard a package
//! that a coauthor also uses for symbols or custom commands.
use super::super::super::super::syntax::plain_brace;
use super::{command, document_commands, group, option, Patch, PLAIN_BRACES};

pub(super) fn edit(
    input: &str,
    entry: &str,
    enabled: bool,
    insert: &mut String,
    edits: &mut Vec<Patch>,
    nl: &str,
) -> Option<()> {
    let mut loaded = false;
    let mut reset = [None, None];
    for (line, name, args) in document_commands(input) {
        match name {
            "begin" => break,
            "usepackage" | "RequirePackage" => {
                let (_, tail) = option(args).unwrap_or(("", args));
                let (packages, _) = group(tail)?;
                loaded |= packages.split(',').any(|s| s.trim() == "mathtools");
            }
            "let" => {
                let Some(("overbrace" | "underbrace", _)) = command(args.trim_start()) else {
                    continue;
                };
                let (which, after) = plain_brace(args)?;
                let count = line.len() - after.len();
                if !loaded || reset[which].is_some() || line[..count].contains(['%', '\r', '\n']) {
                    return None;
                }
                let start = line.as_ptr().addr() - input.as_ptr().addr();
                let mut end = start + count;
                if (start == 0 || input[..start].ends_with('\n')) && after.starts_with(nl) {
                    end += nl.len();
                }
                reset[which] = Some(Patch {
                    path: entry.into(),
                    start,
                    end,
                    text: String::new(),
                });
            }
            "newcommand" | "renewcommand" | "def" | "gdef" | "edef" => {
                let args = args.trim_start().trim_start_matches('*').trim_start();
                let target = group(args).map_or(args, |(v, _)| v);
                if matches!(
                    command(target.trim()),
                    Some(("overbrace" | "underbrace", _))
                ) {
                    return None;
                }
            }
            _ => {}
        }
    }
    match (enabled, loaded, reset) {
        (true, false, [None, None]) => {
            insert.push_str(r"\usepackage{mathtools}");
            insert.push_str(nl);
        }
        (true, true, [Some(a), Some(b)]) => edits.extend([a, b]),
        (false, true, [None, None]) => {
            for line in PLAIN_BRACES {
                insert.push_str(line);
                insert.push_str(nl);
            }
        }
        _ => return None,
    }
    Some(())
}

#[test]
fn a_spacing_switch_keeps_shared_packages_and_never_edits_a_user_definition() {
    let project = |source: &str, enabled| {
        let mut insert = String::new();
        let mut edits = vec![];
        edit(source, "main.tex", enabled, &mut insert, &mut edits, "\r\n")?;
        let mut result = source.to_owned();
        edits.sort_by_key(|p| p.start);
        for p in edits.into_iter().rev() {
            result.replace_range(p.start..p.end, &p.text);
        }
        Some(format!("{result}{insert}"))
    };
    let loaded = "\\usepackage[fixamsmath]{mathtools, bm} % keep\r\n";
    let plain = project(loaded, false).unwrap();
    assert!(plain.starts_with(loaded));
    assert_eq!(project(&plain, true).unwrap(), loaded);
    assert_eq!(project("", true).unwrap(), "\\usepackage{mathtools}\r\n");
    assert!(project(&format!(r"{loaded}\let\underbrace\mybrace"), false).is_none());
    assert!(project(
        &format!(r"{loaded}\renewcommand{{\overbrace}}[1]{{#1}}"),
        false
    )
    .is_none());
    assert!(project(&format!(r"{loaded}\let\underbrace\LaTeXunderbrace"), true).is_none());
    assert!(project(r"\newcommand{\s}{\usepackage{mathtools}}", false).is_none());
}
