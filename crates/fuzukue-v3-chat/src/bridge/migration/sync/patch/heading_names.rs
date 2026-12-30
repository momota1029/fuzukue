//! The printer sets the title locally at a contents list or bibliography.
//! Project a change to the author's literal preamble declaration without
//! copying the printer's group or changing any other class labels.
use super::super::super::syntax::{document_commands, group};
use super::{BTreeMap, Leaf, Patch};

fn literal(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 512
        && !text.contains([
            '\\', '{', '}', '%', '#', '$', '&', '^', '_', '~', '\n', '\r',
        ])
}

fn printed<'a>(body: &'a str, key: &str) -> Option<(&'a str, usize)> {
    let prefix = format!(r"\renewcommand{{{key}}}");
    let mut titles = body.match_indices(&prefix);
    let (start, _) = titles.next()?;
    if titles.next().is_some() {
        return None;
    }
    let (value, _) = group(&body[start + prefix.len()..])?;
    literal(value).then_some((value, value.as_ptr().addr() - body.as_ptr().addr()))
}

pub(super) fn project(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    entry: &str,
) -> Option<(String, Vec<Patch>)> {
    const BEGIN: &str = r"\begin{document}";
    let (_, old) = before.split_once(BEGIN)?;
    let (_, new) = after.split_once(BEGIN)?;
    let mut edits = vec![];
    let mut undo = vec![];
    for key in [r"\contentsname", r"\abstractname", r"\refname", r"\bibname"] {
        let (Some((a, _)), Some((b, offset))) = (printed(old, key), printed(new, key)) else {
            continue;
        };
        if a == b {
            continue;
        }
        let source = files.get(entry)?;
        let mut declarations = document_commands(source).filter_map(|(_, cmd, tail)| {
            if cmd != "renewcommand" {
                return None;
            }
            let (name, rest) = group(tail.strip_prefix('*').unwrap_or(tail))?;
            (name.trim() == key).then_some(rest)
        });
        let (value, _) = group(declarations.next()?)?;
        let value = value.trim();
        if value != a || declarations.next().is_some() {
            return None;
        }
        let start = value.as_ptr().addr() - source.as_ptr().addr();
        let end = start + value.len();
        if !leaves
            .iter()
            .any(|s| s.path == entry && s.start <= start && end <= s.end)
        {
            return None;
        }
        edits.push(Patch {
            path: entry.into(),
            start,
            end,
            text: b.into(),
        });
        let at = after.len() - new.len() + offset;
        undo.push((at..at + b.len(), a));
    }
    if edits.is_empty() {
        return None;
    }
    let mut remaining = after.to_owned();
    undo.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, value) in undo {
        remaining.replace_range(range, value);
    }
    Some((remaining, edits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_only_a_unique_literal_in_an_active_leaf() {
        let decl = r"\renewcommand{\contentsname}{目次}";
        let raw = format!("% {decl}\r\n{decl} % 章\r\n\\begin{{document}}\r\n");
        let start = raw.rfind("目次").unwrap();
        let before = format!(r"\begin{{document}}\begingroup{decl}\tableofcontents\endgroup");
        let apply = |src: &str, limit, title: &str| {
            let files = BTreeMap::from([("main.tex".into(), src.into())]);
            let leaf = Leaf {
                path: "main.tex".into(),
                start: 0,
                end: limit,
            };
            project(
                &before,
                &before.replace("目次", title),
                &files,
                &[leaf],
                "main.tex",
            )
        };
        let (other, edits) = apply(&raw, raw.len(), "章の一覧").unwrap();
        assert_eq!(other, before);
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].start, start);
        assert_eq!(edits[0].end, start + "目次".len());
        assert!(apply(&raw, start, "一覧").is_none());
        assert!(apply(&format!("{decl}\n{raw}"), usize::MAX, "一覧").is_none());
        assert!(apply(&raw, raw.len(), r"\emph{一覧}").is_none());
    }
}
