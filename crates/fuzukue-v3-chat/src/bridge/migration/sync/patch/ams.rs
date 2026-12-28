//! Match only the AMS and jsclasses registers emitted by the structured
//! printer. The rest of the preamble must be identical in both printouts.
//! The caller imports the patched project again before it can be written.
use super::super::super::syntax::{command, document_commands, group};
use super::{BTreeMap, Leaf, Patch};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Key {
    Leading,
    Indent,
    Hyphen,
    Bottom,
    Stretch,
}

impl Key {
    fn default(self) -> &'static str {
        match self {
            Self::Leading => "1",
            Self::Indent => "12pt",
            Self::Hyphen => "10000",
            Self::Bottom => r"\flushbottom",
            Self::Stretch => "0em",
        }
    }

    fn declaration(self, value: &str, newline: &str) -> String {
        match self {
            Self::Leading => format!(r"\linespread{{{value}}}"),
            Self::Indent => format!(
                r"\setlength{{\normalparindent}}{{{value}}}{newline}\setlength{{\parindent}}{{\normalparindent}}"
            ),
            Self::Hyphen => format!(r"\brokenpenalty={value}"),
            Self::Bottom => value.into(),
            Self::Stretch => format!(r"\setlength{{\emergencystretch}}{{{value}}}"),
        }
    }
}

// This recognizer also accepts simple direct assignments in the source.
// Never replace an expression or make an edit inside a macro definition.
fn literal(line: &str) -> Option<(Key, &str)> {
    let (cmd, rest) = command(line)?;
    let (key, value, suffix) = match cmd {
        "raggedbottom" | "flushbottom" if rest.is_empty() => return Some((Key::Bottom, line)),
        "brokenpenalty" => (Key::Hyphen, rest.trim_start_matches([' ', '=']), ""),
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
                ("renewcommand", r"\baselinestretch") => (Key::Leading, v, ""),
                _ => return None,
            }
        }
        "parindent" | "normalparindent" => (Key::Indent, rest.trim_start_matches([' ', '=']), "pt"),
        "emergencystretch" => (Key::Stretch, rest.trim_start_matches([' ', '=']), "em"),
        _ => return None,
    };
    let value = value.trim();
    let number = value.strip_suffix(suffix)?;
    if key == Key::Hyphen {
        return number.parse::<i32>().ok().map(|_| (key, value));
    }
    if number.is_empty()
        || !number.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || !number.parse::<f64>().ok()?.is_finite()
    {
        return None;
    }
    Some((key, value))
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
        "jsarticle" | "jsbook" | "jsreport" | "ltjsarticle" | "ltjsbook" | "ltjsreport" => false,
        _ => return None,
    };
    while let Some(line) = lines.next() {
        if let Some((key, value)) =
            literal(line).filter(|(k, _)| ams || matches!(k, Key::Hyphen | Key::Stretch))
        {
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

// Track top-level, standalone settings and a safe insertion point before
// the real document environment, skipping comments, verbatim and groups.
struct Place {
    value: Range<usize>,
    command: Range<usize>,
}

fn locations(input: &str) -> Option<(usize, BTreeMap<Key, Place>)> {
    let mut found = BTreeMap::new();
    for (s, cmd, _) in document_commands(input) {
        let at = s.as_ptr().addr() - input.as_ptr().addr();
        match cmd {
            "begin" => return Some((at, found)),
            "linespread" | "parindent" | "normalparindent" | "emergencystretch" | "setlength"
            | "renewcommand" | "brokenpenalty" | "raggedbottom" | "flushbottom" => {
                // Bound the line scan on generated single-line preambles.
                let start = input.ceil_char_boundary(at.saturating_sub(512));
                let prefix = input[start..at].rsplit('\n').next()?;
                if (start == 0 || prefix.len() < at - start) && prefix.trim().is_empty() {
                    let line = s[..s.floor_char_boundary(512.min(s.len()))]
                        .split(['\n', '%'])
                        .next()?
                        .trim_end();
                    if let Some((key, value)) = literal(line).filter(|_| line.len() < 512) {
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
    let (old, _) = before.split_once(BEGIN)?;
    let (new, body) = after.split_once(BEGIN)?;
    if old == new {
        return None;
    }
    let (fixed, a) = printed(old)?;
    let (also_fixed, b) = printed(new)?;
    if fixed != also_fixed {
        return None;
    }
    let input = files.get(entry)?;
    let (at, places) = locations(input)?;
    let newline = if input.contains("\r\n") { "\r\n" } else { "\n" };
    let mut edits = vec![];
    let mut insert = String::new();
    for key in [
        Key::Leading,
        Key::Indent,
        Key::Hyphen,
        Key::Bottom,
        Key::Stretch,
    ] {
        if a.get(&key) == b.get(&key) {
            continue;
        }
        let value = b.get(&key).copied().unwrap_or_else(|| key.default());
        if let Some(place) = places.get(&key) {
            // jsarticle distinguishes the class default from an explicit
            // zero. Leave the comment and line terminator with the author.
            let reset = key == Key::Stretch
                && !b.contains_key(&key)
                && fixed
                    .iter()
                    .any(|s| s.starts_with(r"\documentclass") && !s.ends_with("{amsart}"));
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
            BTreeMap::from([(Key::Hyphen, "-5"), (Key::Stretch, "2em")])
        );
        assert!(printed(&input.replace("jsarticle", "article")).is_none());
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
