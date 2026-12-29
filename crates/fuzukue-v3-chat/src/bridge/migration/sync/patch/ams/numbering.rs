//! Keep amsart tag placement and equation numbering in the entry file.
//! Use the original byte ranges so unrelated class options and comments
//! never pass through a generated preamble.
use super::{document_commands, group, option, Patch};

fn edit(input: &str, path: &str, token: &str, text: String) -> Patch {
    let start = token.as_ptr().addr() - input.as_ptr().addr();
    Patch {
        path: path.into(),
        start,
        end: start + token.len(),
        text,
    }
}

// A tag option belongs to either the class or amsmath. Never add another
// option to override an ambiguous pair or to split a shared package list.
pub(super) fn tag_side(input: &str, entry: &str, side: &str) -> Option<Patch> {
    let mut class = None;
    let mut switch = None;
    for (_, name, tail) in document_commands(input) {
        if name == "begin" {
            break;
        }
        let declaration = name == "documentclass";
        if !declaration && !matches!(name, "usepackage" | "RequirePackage") {
            continue;
        }
        let (args, rest) = option(tail).map_or((None, tail), |(v, t)| (Some(v), t));
        let (names, _) = group(rest)?;
        if declaration {
            if names.trim() != "amsart" || class.replace((tail, args)).is_some() {
                return None;
            }
        } else if !names.split(',').any(|s| s.trim() == "amsmath") {
            continue;
        }
        let Some(args) = args else { continue };
        for key in args
            .split(',')
            .map(str::trim)
            .filter(|s| matches!(*s, "reqno" | "leqno"))
        {
            if (!declaration && names.contains(',')) || args.contains('%') || switch.is_some() {
                return None;
            }
            switch = Some(edit(input, entry, key, side.into()));
        }
    }
    let (tail, args) = class?;
    if switch.is_some() {
        return switch;
    }
    if side != "reqno" {
        return None;
    }
    Some(match args {
        None => edit(input, entry, &tail[..0], format!("[{side}]")),
        Some(opts) if !opts.contains(['%', '\\', '{', '}']) => {
            let before = opts.trim_end();
            let sep = if before.is_empty() || before.ends_with(',') {
                ""
            } else {
                ","
            };
            edit(
                input,
                entry,
                &opts[before.len()..before.len()],
                format!("{sep}{side}"),
            )
        }
        _ => return None,
    })
}

pub(super) fn remove_sections(input: &str, entry: &str) -> Option<Patch> {
    let mut found = None;
    for (line, name, tail) in document_commands(input) {
        if name == "begin" {
            break;
        }
        if !matches!(name, "numberwithin" | "counterwithin" | "counterwithout") {
            continue;
        }
        let (what, rest) = group(tail)?;
        if what != "equation" {
            continue;
        }
        let (within, after) = group(rest)?;
        let token = &line[..line.len() - after.len()];
        if found.is_some()
            || name == "counterwithout"
            || within != "section"
            || token.contains(['%', '\r', '\n'])
        {
            return None;
        }
        found = Some(edit(input, entry, token, String::new()));
    }
    found
}
