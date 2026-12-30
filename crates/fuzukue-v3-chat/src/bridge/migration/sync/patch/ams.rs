//! Match only the AMS and jsclasses registers emitted by the structured
//! printer. The rest of the preamble must be identical in both printouts.
//! The caller imports the patched project again before it can be written.
use super::super::super::registers::{
    float_length, register, FloatLength, Register, FLOAT_LENGTHS, REGISTERS,
};
use super::super::super::syntax::{command, document_commands, group, option, PLAIN_BRACES};
use super::{BTreeMap, Leaf, Patch};
use std::ops::Range;

mod braces;
mod numbering;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Key {
    Leading,
    Indent,
    Length(FloatLength),
    Integer(Register),
    Bottom,
    Stretch,
    LatinModern,
    Xurl,
    Optical,
    TagSide,
    Equations,
    Braces,
}

impl Key {
    fn default(self, ams: bool) -> String {
        match self {
            Self::Leading => "1",
            Self::Indent => "12pt",
            Self::Length(length) => {
                let pts = length.points;
                return match length.elastic {
                    None => format!("{pts}pt"),
                    Some((plus, minus)) => format!("{pts}pt plus {plus}pt minus {minus}pt"),
                };
            }
            Self::Integer(reg) => return reg.initial(ams).to_string(),
            Self::Bottom => r"\flushbottom",
            Self::Stretch => "0em",
            Self::LatinModern | Self::Xurl => "",
            Self::Optical => r"\usepackage[activate=false]{microtype}",
            Self::TagSide => "leqno",
            Self::Equations | Self::Braces => "",
        }
        .to_owned()
    }

    fn integer(self) -> bool {
        matches!(self, Self::Integer(_))
    }

    fn declaration(self, value: &str, newline: &str) -> String {
        match self {
            Self::Leading => format!(r"\linespread{{{value}}}"),
            Self::Indent => format!(
                r"\setlength{{\normalparindent}}{{{value}}}{newline}\setlength{{\parindent}}{{\normalparindent}}"
            ),
            Self::Length(length) => format!(r"\setlength{{\{}}}{{{value}}}", length.name),
            Self::Integer(reg) => format!(r"\{}={value}", reg.name),
            Self::Bottom
            | Self::Optical
            | Self::LatinModern
            | Self::Xurl
            | Self::Equations
            | Self::TagSide
            | Self::Braces => value.into(),
            Self::Stretch => format!(r"\setlength{{\emergencystretch}}{{{value}}}"),
        }
    }
}

// This recognizer also accepts simple direct assignments in the source.
// Never replace an expression or make an edit inside a macro definition.
fn literal(line: &str) -> Option<(Key, &str)> {
    let (cmd, rest) = command(line)?;
    let (key, value, suffix) = match cmd {
        "usepackage" if line == r"\usepackage{lmodern}" => return Some((Key::LatinModern, line)),
        "usepackage" if line == r"\usepackage{xurl}" => return Some((Key::Xurl, line)),
        "usepackage" if optics(line).is_some() => return Some((Key::Optical, line)),
        "raggedbottom" | "flushbottom" if rest.is_empty() => return Some((Key::Bottom, line)),
        _ if register(cmd).is_some() => {
            let reg = register(cmd)?;
            let rest = rest.trim_start();
            (
                Key::Integer(reg),
                rest.strip_prefix('=').unwrap_or(rest),
                "",
            )
        }
        "linespread" => (
            Key::Leading,
            group(rest).filter(|(_, t)| t.is_empty())?.0,
            "",
        ),
        "setlength" | "renewcommand" => {
            let (name, tail) = group(rest)?;
            let (v, _) = group(tail).filter(|(_, t)| t.is_empty())?;
            match (cmd, name.trim()) {
                ("setlength", r"\normalparindent" | r"\parindent") => (Key::Indent, v, "pt"),
                ("setlength", r"\emergencystretch") => (Key::Stretch, v, "em"),
                ("setlength", name) => {
                    (Key::Length(float_length(name.strip_prefix('\\')?)?), v, "")
                }
                ("renewcommand", r"\baselinestretch") => (Key::Leading, v, ""),
                _ => return None,
            }
        }
        "parindent" | "normalparindent" => (Key::Indent, rest.trim_start_matches([' ', '=']), "pt"),
        "emergencystretch" => (Key::Stretch, rest.trim_start_matches([' ', '=']), "em"),
        _ => {
            let tail = rest.trim_start();
            (
                Key::Length(float_length(cmd)?),
                tail.strip_prefix('=').unwrap_or(tail),
                "",
            )
        }
    };
    let value = value.trim();
    let number = if matches!(key, Key::Length(_)) {
        ["pt", "pc", "em", "ex", "mm", "cm", "bp", "in"]
            .into_iter()
            .find_map(|unit| value.strip_suffix(unit))?
            .trim_end()
    } else {
        value.strip_suffix(suffix)?
    };
    if let Key::Integer(reg) = key {
        return reg.value(number).map(|_| (key, value));
    }
    if number.is_empty()
        || !number.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || !number.parse::<f64>().ok()?.is_finite()
    {
        return None;
    }
    Some((key, value))
}

// Limit removal to a literal, unambiguous package in the entry file.
// Preserve any other names, all options, trailing comments and newlines.
fn remove_package(input: &str, target: &str) -> Option<Range<usize>> {
    let mut result = None;
    for (s, name, tail) in document_commands(input) {
        if name == "begin" {
            break;
        }
        if !matches!(name, "usepackage" | "RequirePackage") {
            continue;
        }
        let (keys, rest) = option(tail).unwrap_or(("", tail));
        let (names, after) = group(rest)?;
        let start = names.as_ptr().addr() - input.as_ptr().addr();
        let parts: Vec<_> = names.split(',').collect();
        for (i, raw) in parts.iter().enumerate().filter(|(_, n)| n.trim() == target) {
            let declaration = &s[..s.len() - after.len()];
            if result.is_some()
                || declaration.contains(['%', '\n', '\r'])
                || after.trim_start().starts_with('[')
            {
                return None;
            }
            let at = raw.as_ptr().addr() - input.as_ptr().addr();
            let end = at + raw.len();
            result = Some(if parts.len() == 1 {
                if !keys.is_empty() {
                    return None;
                }
                let base = s.as_ptr().addr() - input.as_ptr().addr();
                base..base + declaration.len()
            } else if i == 0 {
                start..end + 1 + parts[1].len() - parts[1].trim_start().len()
            } else {
                at - 1..end
            });
        }
    }
    result
}

fn optics(package: &str) -> Option<&'static str> {
    Some(match package {
        r"\usepackage{microtype}" => "activate=true",
        r"\usepackage[expansion=false]{microtype}" => "protrusion=true,expansion=false",
        r"\usepackage[protrusion=false]{microtype}" => "protrusion=false,expansion=true",
        r"\usepackage[activate=false]{microtype}" => "activate=false",
        _ => return None,
    })
}

// A bare, dedicated package declaration can be changed in place. For
// combined packages, options supplied elsewhere or a local style, keep
// the author's declarations and add a single override to the preamble.
// Reuse that override on future edits. Never unload a package: macros
// such as \textls may still be needed in the document body.
fn optical_edit(input: &str, prior: bool, value: &str) -> Option<(Option<Range<usize>>, String)> {
    let mut loaded = prior;
    let mut package = None;
    let mut setup = None;
    let mut override_only = false;
    for (s, cmd, tail) in document_commands(input) {
        let at = s.as_ptr().addr() - input.as_ptr().addr();
        match cmd {
            "begin" => break,
            "microtypesetup" => {
                let (keys, _) = group(tail)?;
                let start = keys.as_ptr().addr() - input.as_ptr().addr();
                override_only = true;
                setup = matches!(
                    keys,
                    "activate=true"
                        | "activate=false"
                        | "protrusion=true,expansion=false"
                        | "protrusion=false,expansion=true"
                )
                .then_some(start..start + keys.len());
            }
            "PassOptionsToPackage" | "usepackage" | "RequirePackage" => {
                let pass = cmd == "PassOptionsToPackage";
                let (_, rest) = if pass {
                    group(tail)?
                } else {
                    option(tail).unwrap_or(("", tail))
                };
                let (names, after) = group(rest)?;
                if !names.split(',').any(|n| n.trim() == "microtype") {
                    continue;
                }
                let len = s.len() - after.len();
                override_only |= pass || package.is_some() || optics(&s[..len]).is_none();
                if !pass {
                    loaded = true;
                    package = Some(at..at + len);
                    setup = None;
                }
            }
            _ => {}
        }
    }
    if loaded && (override_only || package.is_none()) {
        let keys = optics(value)?;
        let text = if setup.is_some() {
            keys.to_owned()
        } else {
            format!(r"\microtypesetup{{{keys}}}")
        };
        Some((setup, text))
    } else {
        Some((package, value.to_owned()))
    }
}

fn printed(head: &str) -> Option<(Vec<&str>, BTreeMap<Key, &str>)> {
    let mut fields = BTreeMap::new();
    let mut other = vec![];
    let mut lines = head.lines();
    let class = head
        .lines()
        .find(|line| line.starts_with(r"\documentclass"))?
        .rsplit_once('{')?
        .1
        .strip_suffix('}')?;
    let ams = match class {
        "amsart" => true,
        "article" => false,
        "jsarticle" | "jsbook" | "jsreport" | "ltjsarticle" | "ltjsbook" | "ltjsreport" => false,
        _ => return None,
    };
    while let Some(line) = lines.next() {
        if ams {
            // A definition sign may require the package independently
            // of the document's choice of brace spacing.
            if let Some(plain) = match line {
                r"\usepackage{amssymb,mathtools}" => Some(r"\usepackage{amssymb}"),
                r"\usepackage{amssymb,mathtools,bm}" => Some(r"\usepackage{amssymb,bm}"),
                _ => None,
            } {
                if fields.insert(Key::Braces, "mathtools").is_some() {
                    return None;
                }
                other.push(plain);
                continue;
            }
            if line == PLAIN_BRACES[0] {
                if lines.next()? != PLAIN_BRACES[1] {
                    return None;
                }
                fields.remove(&Key::Braces)?;
                continue;
            }
            if let Some(args) = line.strip_prefix(r"\documentclass") {
                let (opts, tail) = option(args).unwrap_or(("", args));
                if tail != "{amsart}" {
                    return None;
                }
                other.push(r"\documentclass{amsart}");
                for name in opts.split(',').filter(|s| !s.is_empty()) {
                    if matches!(name, "leqno" | "reqno") {
                        if fields.insert(Key::TagSide, name).is_some() {
                            return None;
                        }
                    } else {
                        other.push(name);
                    }
                }
                continue;
            }
            if line == r"\numberwithin{equation}{section}" {
                if fields.insert(Key::Equations, line).is_some() {
                    return None;
                }
                continue;
            }
        }
        if let Some((key, value)) = literal(line).filter(|(k, _)| {
            ams || k.integer()
                || *k == Key::Stretch
                || class == "article" && matches!(k, Key::LatinModern | Key::Xurl | Key::Optical)
        }) {
            if fields.insert(key, value).is_some() {
                return None;
            }
            if key == Key::Indent && lines.next()? != r"\setlength{\parindent}{\normalparindent}" {
                return None;
            }
        } else {
            other.push(line);
        }
    }
    Some((other, fields))
}

// The printer selects T1 for Latin Modern, including on ASCII input.
// These defaults in the two generated preambles are not instructions
// to add or delete the author's encoding declarations in the source.
fn same_font_preamble(left: &[&str], right: &[&str]) -> bool {
    let without_encoding = |line: &&str| {
        // The generated article has an empty line in the font slot
        // when no package is needed. The source preamble stays intact.
        !matches!(
            *line,
            "" | r"\usepackage[T1]{fontenc}" | r"\usepackage[utf8]{inputenc}"
        )
    };
    left.iter()
        .copied()
        .filter(without_encoding)
        .eq(right.iter().copied().filter(without_encoding))
}

// Track top-level, standalone settings and a safe insertion point before
// the real document environment, skipping comments, verbatim and groups.
struct Place {
    value: Range<usize>,
    command: Range<usize>,
}

// Accept a row of adjacent integer assignments only when the whole
// line is understood. Keep the author's spacing, comment and line ending.
fn integer_line(line: &str, base: usize) -> Option<Vec<(Key, Place)>> {
    let mut remaining = line;
    let mut result = vec![];
    while let Some(tail) = remaining.strip_prefix('\\') {
        let size = tail.find('\\').unwrap_or(tail.len()) + 1;
        let item = remaining[..size].trim_end();
        let (key, value) = literal(item).filter(|(k, _)| k.integer())?;
        let start = base + line.len() - remaining.len();
        let at = start + item.len() - value.len();
        result.push((
            key,
            Place {
                value: at..at + value.len(),
                command: start..start + item.len(),
            },
        ));
        remaining = &remaining[size..];
    }
    (!result.is_empty() && remaining.is_empty()).then_some(result)
}

fn locations(input: &str) -> Option<(usize, BTreeMap<Key, Place>)> {
    let mut found = BTreeMap::new();
    for (s, cmd, tail) in document_commands(input) {
        let at = s.as_ptr().addr() - input.as_ptr().addr();
        // A later expression or addition invalidates the last editable
        // literal. In this case append an override after the expression.
        let target = if matches!(cmd, "setlength" | "addtolength") {
            group(tail).and_then(|(name, _)| name.trim().strip_prefix('\\'))
        } else {
            Some(cmd)
        };
        if let Some(length) = target.and_then(float_length) {
            found.remove(&Key::Length(length));
        }
        match cmd {
            "begin" => return Some((at, found)),
            // These class commands replace both registers. A literal in
            // an earlier line no longer controls either value.
            "sloppy" | "fussy" => {
                found.remove(&Key::Stretch);
                found.remove(&Key::Integer(register("tolerance")?));
            }
            _ if matches!(
                cmd,
                "linespread"
                    | "parindent"
                    | "normalparindent"
                    | "emergencystretch"
                    | "setlength"
                    | "renewcommand"
                    | "raggedbottom"
                    | "flushbottom"
            ) || register(cmd).is_some()
                || float_length(cmd).is_some() =>
            {
                // Bound the line scan on generated single-line preambles.
                let start = input.ceil_char_boundary(at.saturating_sub(512));
                let prefix = input[start..at].rsplit('\n').next()?;
                if (start == 0 || prefix.len() < at - start) && prefix.trim().is_empty() {
                    let line = s[..s.floor_char_boundary(512.min(s.len()))]
                        .split(['\n', '%'])
                        .next()?
                        .trim_end();
                    if line.len() >= 512 {
                        continue;
                    }
                    if let Some(entries) = integer_line(line, at) {
                        found.extend(entries);
                    } else if let Some((key, value)) = literal(line) {
                        let start = value.as_ptr().addr() - input.as_ptr().addr();
                        found.insert(
                            key,
                            Place {
                                value: start..start + value.len(),
                                command: at..at + line.len(),
                            },
                        );
                    }
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn project(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    entry: &str,
) -> Option<(String, Vec<Patch>)> {
    const BEGIN: &str = r"\begin{document}";
    let (old, previous) = before.split_once(BEGIN)?;
    let (new, body) = after.split_once(BEGIN)?;
    if old == new {
        return None;
    }
    let (fixed, a) = printed(old)?;
    let (also_fixed, b) = printed(new)?;
    if fixed != also_fixed
        && (a.get(&Key::LatinModern) == b.get(&Key::LatinModern)
            || !same_font_preamble(&fixed, &also_fixed))
    {
        return None;
    }
    let input = files.get(entry)?;
    let ams = fixed
        .iter()
        .any(|s| s.starts_with(r"\documentclass") && s.ends_with("{amsart}"));
    let (at, places) = locations(input)?;
    let newline = if input.contains("\r\n") { "\r\n" } else { "\n" };
    let mut edits = vec![];
    let mut insert = String::new();
    for key in [Key::Leading, Key::Indent]
        .into_iter()
        .chain(FLOAT_LENGTHS.into_iter().map(Key::Length))
        .chain(REGISTERS.iter().copied().map(Key::Integer))
        .chain([
            Key::Bottom,
            Key::Stretch,
            Key::LatinModern,
            Key::Xurl,
            Key::Optical,
            Key::TagSide,
            Key::Equations,
            Key::Braces,
        ])
    {
        if a.get(&key) == b.get(&key) {
            continue;
        }
        let reset_value;
        let value = match b.get(&key) {
            Some(&value) => value,
            None => {
                reset_value = key.default(ams);
                reset_value.as_str()
            }
        };
        if key == Key::Braces {
            let uses = |s: &str| s.contains(r"\underbrace{") || s.contains(r"\overbrace{");
            if !uses(previous) || !uses(body) {
                return None;
            }
            braces::edit(
                input,
                entry,
                !value.is_empty(),
                &mut insert,
                &mut edits,
                newline,
            )?;
        } else if key == Key::TagSide {
            edits.push(numbering::tag_side(input, entry, value)?);
        } else if key == Key::Equations && value.is_empty() {
            edits.push(numbering::remove_sections(input, entry)?);
        } else if matches!(key, Key::LatinModern | Key::Xurl) && value.is_empty() {
            let package = if key == Key::LatinModern {
                "lmodern"
            } else {
                "xurl"
            };
            let range = remove_package(input, package)?;
            edits.push(Patch {
                path: entry.into(),
                start: range.start,
                end: range.end,
                text: String::new(),
            });
        } else if key == Key::Optical {
            let (range, text) = optical_edit(input, a.contains_key(&key), value)?;
            if let Some(range) = range {
                edits.push(Patch {
                    path: entry.into(),
                    start: range.start,
                    end: range.end,
                    text,
                });
            } else {
                insert.push_str(&text);
                insert.push_str(newline);
            }
        } else if let Some(place) = places.get(&key) {
            // jsarticle distinguishes the class default from an explicit
            // zero. Leave the comment and line terminator with the author.
            let reset = key == Key::Stretch && !b.contains_key(&key) && !ams;
            let range = if reset { &place.command } else { &place.value };
            edits.push(Patch {
                path: entry.into(),
                start: range.start,
                end: range.end,
                text: if reset { String::new() } else { value.into() },
            });
        } else {
            insert.push_str(&key.declaration(value, newline));
            insert.push_str(newline);
        }
    }
    if !insert.is_empty() {
        if at != 0 && !input[..at].ends_with('\n') {
            insert.insert_str(0, newline);
        }
        edits.push(Patch {
            path: entry.into(),
            start: at,
            end: at,
            text: insert,
        });
    }
    if edits.is_empty()
        || !edits.iter().all(|edit| {
            leaves
                .iter()
                .any(|leaf| leaf.path == entry && leaf.start <= edit.start && edit.end <= leaf.end)
        })
    {
        return None;
    }
    Some((format!("{old}{BEGIN}{body}"), edits))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn apply(original: &str, old: &str, new: &str) -> Option<(String, String)> {
        let path = "paper.tex";
        let leaf = Leaf {
            path: path.into(),
            start: 0,
            end: original.len(),
        };
        let files = BTreeMap::from([(path.to_owned(), original.to_owned())]);
        let print = |settings, body| {
            format!("\\documentclass[11pt]{{amsart}}\n{settings}\\begin{{document}}\n{body}")
        };
        let (modified, mut patches) = project(
            &print(old, "old"),
            &print(new, "new"),
            &files,
            &[leaf],
            path,
        )?;
        patches.sort_by_key(|p| p.start);
        let mut out = original.to_owned();
        for p in patches.into_iter().rev() {
            out.replace_range(p.start..p.end, &p.text);
        }
        assert_eq!(modified, print(old, "new"));
        Some((out, modified))
    }

    #[test]
    fn line_parameters_after_sloppy_override_the_switch_not_shadowed_registers() {
        let doc = "\\documentclass{amsart}\r\n\\tolerance=42\r\n\\emergencystretch=1em\r\n\\sloppy % class macro\r\n\\begin{document}";
        let old = "\\tolerance=9999\n\\setlength{\\emergencystretch}{3em}\n";
        let new = "\\tolerance=250\n\\hyphenpenalty=10000\n";
        let changed = apply(doc, old, new).unwrap().0;
        assert_eq!(changed, doc.replace("\\begin", "\\tolerance=250\r\n\\hyphenpenalty=10000\r\n\\setlength{\\emergencystretch}{0em}\r\n\\begin"));
        assert_eq!(
            apply(&changed, new, "").unwrap().0,
            changed.replace("=250", "=200").replace("=10000", "=50")
        );
    }

    #[test]
    fn changing_adjacent_integer_settings_leaves_the_other_bytes_in_place() {
        let doc = "\\documentclass{amsart}\r\n\\clubpenalty=0\r\n  \\clubpenalty = +45  \\widowpenalty=-10\\displaywidowpenalty 90 % notes\r\n\\begin{document}";
        let old = "\\clubpenalty=45\n\\widowpenalty=-10\n\\displaywidowpenalty=90\n";
        let new = "\\clubpenalty=45\n\\widowpenalty=300\n";
        let edited = apply(doc, old, new).unwrap().0;
        assert_eq!(edited, doc.replace("-10", "300").replace(" 90", " 50"));
        assert_eq!(
            apply(&edited, new, "").unwrap().0,
            edited.replace("+45", "10000").replace("300", "10000")
        );
        assert!(integer_line(r"\clubpenalty==250", 0).is_none());
        assert!(integer_line(r"\clubpenalty=10\widowpenalty=\numexpr3+4\relax", 0).is_none());
    }

    #[test]
    fn article_keeps_source_encoding_and_combined_packages() {
        let path = "paper.tex";
        let source = "\\documentclass{article}\r\n\\usepackage[T1]{fontenc}\r\n\\usepackage{amsmath, lmodern, microtype} % fonts\r\n\\begin{document}";
        let leaf = Leaf {
            path: path.into(),
            start: 0,
            end: source.len(),
        };
        let files = BTreeMap::from([(path.to_owned(), source.to_owned())]);
        let old = "\\documentclass[10pt]{article}\n\\usepackage[T1]{fontenc}\n\\usepackage{lmodern}\n\\begin{document}\nOld";
        let new = "\\documentclass[10pt]{article}\n\n\\begin{document}\nNew";
        let (body, edits) = project(old, new, &files, std::slice::from_ref(&leaf), path).unwrap();
        assert_eq!(body, old.replace("Old", "New"));
        assert_eq!(edits.len(), 1);
        let mut updated = source.to_owned();
        updated.replace_range(edits[0].start..edits[0].end, &edits[0].text);
        assert_eq!(updated, source.replace("lmodern, ", ""));
        let unrelated = new.replace("\n\n", "\n\\usepackage{fontspec}\n");
        assert!(project(old, &unrelated, &files, &[leaf], path).is_none());
    }

    #[test]
    fn changing_the_text_face_does_not_drop_the_authors_encoding() {
        let doc = "\\documentclass{amsart}\r\n\\usepackage[T1]{fontenc} % keep\r\n\\usepackage{lmodern, microtype} % fonts\r\n\\begin{document}";
        let old = "\\usepackage[T1]{fontenc}\n\\usepackage{lmodern}\n\\usepackage{microtype}\n";
        let new = "\\usepackage{microtype}\n";
        let edited = apply(doc, old, new).unwrap().0;
        assert_eq!(edited, doc.replace("lmodern, ", ""));
        assert_eq!(
            apply(&edited, new, old).unwrap().0,
            edited.replace("\\begin", "\\usepackage{lmodern}\r\n\\begin")
        );
        assert!(apply(doc, old, &format!("\\usepackage[OT2]{{fontenc}}\n{new}")).is_none());
        assert!(apply(doc, old, &format!("\\usepackage{{geometry}}\n{new}")).is_none());
        assert!(apply(doc, old, &old.replace("\\usepackage[T1]{fontenc}\n", "")).is_none());
    }

    #[test]
    fn equation_style_edits_keep_the_authors_class_options_and_numbering_comments() {
        let print = |args: &str, sec: &str| {
            format!("\\documentclass{args}{{amsart}}\n{sec}\\begin{{document}}\nbody")
        };
        let base = print("[11pt]", "");
        let per_section = print("[11pt,reqno]", "\\numberwithin{equation}{section}\n");
        let path = "main.tex";
        let transfer = |a: &str, b: &str, doc: &str| {
            let files = BTreeMap::from([(path.to_owned(), doc.to_string())]);
            let leaf = Leaf {
                path: path.into(),
                start: 0,
                end: doc.len(),
            };
            let (_, mut edits) = project(a, b, &files, &[leaf], path)?;
            edits.sort_by_key(|e| e.start);
            let mut out = doc.to_string();
            for edit in edits.into_iter().rev() {
                out.replace_range(edit.start..edit.end, &edit.text);
            }
            Some(out)
        };
        let doc = "\\documentclass[11pt, leqno, draft]{amsart} % keep\r\n\\begin{document}";
        let next="\\documentclass[11pt, reqno, draft]{amsart} % keep\r\n\\numberwithin{equation}{section}\r\n\\begin{document}";
        assert_eq!(transfer(&base, &per_section, doc).as_deref(), Some(next));
        let commented = next.replace(
            "numberwithin{equation}{section}",
            "counterwithin{equation}{section} % eqs",
        );
        let expected = doc.replace("\\begin", " % eqs\r\n\\begin");
        assert_eq!(transfer(&per_section, &base, &commented), Some(expected));
        let plain = "\\documentclass{amsart}\n\\begin{document}";
        assert!(transfer(&base, &per_section, plain)
            .unwrap()
            .contains(r"\documentclass[reqno]{amsart}"));
        for ambiguous in [
            next.replace("reqno", "leqno,reqno"),
            next.replace("\\begin", "\\counterwithin{equation}{section}\n\\begin"),
        ] {
            assert!(transfer(&per_section, &base, &ambiguous).is_none());
        }
        assert!(transfer(&base, &per_section.replace("11pt", "12pt"), doc).is_none());
    }

    #[test]
    fn a_font_change_keeps_other_packages_comments_and_local_commands() {
        let doc =
            "\\documentclass{amsart}\n\\usepackage{lmodern, microtype} % fonts\n\\begin{document}";
        let old = "\\usepackage{lmodern}\n\\usepackage{microtype}\n";
        let new = "\\usepackage{microtype}\n";
        let (edited, _) = apply(doc, old, new).unwrap();
        assert_eq!(edited, doc.replace("lmodern, ", ""));
        let (restored, _) = apply(&edited, new, old).unwrap();
        assert_eq!(
            restored,
            edited.replace("\\begin", "\\usepackage{lmodern}\n\\begin")
        );
        let remove_lmodern = |s: &str| remove_package(s, "lmodern");
        assert_eq!(remove_lmodern(r"\usepackage[lighttt]{lmodern}"), None);
        assert_eq!(
            remove_lmodern(r"\newcommand{\f}{\usepackage{lmodern}}"),
            None
        );
        assert_eq!(
            remove_lmodern(r"\usepackage{lmodern}\RequirePackage{lmodern}"),
            None
        );
    }

    #[test]
    fn optical_settings_preserve_shared_packages_and_comments() {
        let both = "\\usepackage{microtype}\n";
        let margin = "\\usepackage[expansion=false]{microtype}\n";
        let doc = "\\documentclass{amsart}\r\n\\usepackage{microtype} % keep\r\n\\begin{document}";
        let (edited, _) = apply(doc, both, margin).unwrap();
        assert_eq!(
            edited,
            doc.replace("{microtype}", "[expansion=false]{microtype}")
        );
        let (reset, _) = apply(&edited, margin, "").unwrap();
        assert_eq!(
            reset,
            doc.replace("{microtype}", "[activate=false]{microtype}")
        );
        assert_eq!(apply(&reset, "", both).unwrap().0, doc);
        let shared = doc.replace("{microtype}", "{lmodern, microtype}");
        let (edited, _) = apply(&shared, both, margin).unwrap();
        assert_eq!(
            edited,
            shared.replace(
                "\\begin",
                "\\microtypesetup{protrusion=true,expansion=false}\r\n\\begin"
            )
        );
        let (reset, _) = apply(&edited, margin, "").unwrap();
        assert_eq!(
            reset,
            edited.replace("protrusion=true,expansion=false", "activate=false")
        );
        let (restored, _) = apply(&reset, "", both).unwrap();
        assert_eq!(restored, reset.replace("activate=false", "activate=true"));
        let plain = "\\documentclass{amsart}\n% \\usepackage{microtype}\n\\begin{document}";
        assert_eq!(
            apply(plain, "", both).unwrap().0,
            plain.replace("\\begin", &format!("{both}\\begin"))
        );
    }

    #[test]
    fn float_gaps_restore_the_flexible_class_skips() {
        let original = "\\documentclass{amsart}\n\\intextsep=1pc % caption\n\\setlength{\\textfloatsep}{7pt}\n\\begin{document}";
        let before = "\\setlength{\\intextsep}{12pt}\n\\setlength{\\textfloatsep}{7pt}\n";
        let after = "\\setlength{\\textfloatsep}{0pt}\n\\setlength{\\floatsep}{9.5pt}\n";
        let wanted = original
            .replace("1pc", "12pt plus 6pt minus 4pt")
            .replace("7pt", "0pt")
            .replace("\\begin", "\\setlength{\\floatsep}{9.5pt}\n\\begin");
        assert_eq!(apply(original, before, after).unwrap().0, wanted);
    }

    #[test]
    fn caption_lengths_replace_only_the_active_literal() {
        let head = "\\documentclass{amsart}\n\\captionindent=2pc % keep\n";
        let old = "\\setlength{\\captionindent}{24pt}\n";
        let new = "\\setlength{\\captionindent}{20.5pt}\n";
        let simple = format!("{head}\\begin{{document}}");
        let edited = apply(&simple, old, new).unwrap().0;
        assert_eq!(edited, simple.replace("2pc", "20.5pt"));
        assert_eq!(
            apply(&edited, new, "").unwrap().0,
            simple.replace("2pc", "36pt")
        );
        let added = format!("{head}\\addtolength{{\\captionindent}}{{2pt}}\n\\begin{{document}}");
        assert_eq!(
            apply(&added, &old.replace("24pt", "26pt"), new).unwrap().0,
            added.replace("\\begin", &format!("{new}\\begin"))
        );
        assert!(literal(r"\abovecaptionskip=3pt plus 2pt").is_none());
    }

    #[test]
    fn edits_just_the_last_global_setting_and_keeps_comments_and_groups() {
        let input = r"\documentclass[11pt]{amsart}
\usepackage{amsmath}
\setlength{\parindent}{4pt}
\parindent=8pt % 正本
\begingroup
\parindent=9pt
\endgroup
\iffalse
\parindent=7pt
\begin{document}
\fi
\newcommand{\localstyle}{
  \parindent=10pt
  \raggedbottom
}
% \begin{document}
\emergencystretch = 2em % 保持
\begin{document}
\parindent=1pt
\end{document}
"
        .replace('\n', "\r\n");
        let old = "\\setlength{\\emergencystretch}{2em}\n\\setlength{\\normalparindent}{8pt}\n\\setlength{\\parindent}{\\normalparindent}\n";
        let new = old.replace("8pt", "0pt").replace("2em", "1.5em");
        let (out, _) = apply(&input, old, &new).unwrap();
        assert_eq!(out, input.replace("8pt", "0pt").replace("2em", "1.5em"));
    }

    #[test]
    fn only_shared_registers_are_projected_in_jsclasses() {
        let header = "\\documentclass[uplatex]{jsarticle}\n\\setlength{\\parindent}{4pt}\n";
        let input =
            format!("{header}\\brokenpenalty = -5\n\\setlength{{\\emergencystretch}}{{2em}}\n");
        let (fixed, settings) = printed(&input).unwrap();
        assert_eq!(fixed, header.lines().collect::<Vec<_>>());
        assert_eq!(
            settings,
            BTreeMap::from([
                (Key::Integer(register("brokenpenalty").unwrap()), "-5"),
                (Key::Stretch, "2em")
            ])
        );
        let article = input.replace("[uplatex]{jsarticle}", "{article}");
        assert_eq!(printed(&article).unwrap().1, settings);
        assert!(printed(&input.replace("jsarticle", "book")).is_none());
        assert!(literal(r"\brokenpenalty=5.5").is_none());
    }

    #[test]
    fn inserts_one_block_before_the_document_without_dropping_unrelated_edits() {
        let input = "\\documentclass{amsart}\r\n\\begin{document}Text";
        let settings = "\\linespread{1.25}\n\\brokenpenalty=0\n\\raggedbottom\n";
        let (out, _) = apply(input, "", settings).unwrap();
        assert_eq!(
            out,
            input.replace(r"\begin", &(settings.replace('\n', "\r\n") + r"\begin"))
        );
        let (restored, _) = apply(&out, settings, "").unwrap();
        assert_eq!(
            restored,
            out.replace("1.25", "1")
                .replace("=0", "=10000")
                .replace("raggedbottom", "flushbottom")
        );
        assert!(apply(input, "", &format!("{settings}\\usepackage{{other}}\n")).is_none());
        assert!(apply(input, "", "\\linespread{\\foo}\n").is_none());
        assert!(apply("% \\begin{document}\n", "", settings).is_none());
    }
}
