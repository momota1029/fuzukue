//! The AMS printer groups \thanks after the authors and may move the
//! whole block across \begin{document}. Monotone text alignment can then
//! discard every word in the last author's name. Re-anchor just the
//! literal declaration when it is unique in both streams. Never identify
//! a person by position or by a surname in the running head.
use super::super::super::syntax::{document_commands, group};
use super::{BTreeMap, Leaf, Token};
use std::collections::BTreeSet;

fn active(text: &str) -> BTreeSet<usize> {
    let mut positions = BTreeSet::new();
    let mut input = text;
    for _ in 0..2 {
        let mut rest = None;
        for (s, name, tail) in document_commands(input) {
            match name {
                "title" | "author" => {
                    positions.insert(s.as_ptr().addr() - text.as_ptr().addr());
                }
                "begin" => rest = group(tail).map(|(_, t)| t),
                "maketitle" => return positions,
                _ => {}
            }
        }
        let Some(body) = rest else { break };
        input = body;
    }
    positions
}

type Names<'a> = BTreeMap<Vec<&'a str>, Option<usize>>;

fn names<'a>(tokens: &[Token<'a>], live: impl Fn(Token<'a>) -> bool) -> Names<'a> {
    let mut result = Names::new();
    for (i, &first) in tokens.iter().enumerate() {
        if first.math || !matches!(first.value, r"\author" | r"\title") || !live(first) {
            continue;
        }
        let mut field = vec![first.value];
        let mut short = false;
        let mut body = false;
        let mut words = 0;
        for t in tokens[i + 1..].iter().take(256) {
            if t.leaf != first.leaf || t.offset.saturating_sub(first.offset) > 4096 {
                break;
            }
            match t.value {
                "[" if field.len() == 1 => short = true,
                "]" if short => short = false,
                "{" if !short && !body => body = true,
                "}" | "$" | r"\thanks" if body && words > 0 => {
                    // A numeric affiliation can have different math
                    // syntax in the projection. Leave it out of the edit.
                    result
                        .entry(field)
                        .and_modify(|v| *v = None)
                        .or_insert(Some(i));
                    break;
                }
                "{" | "}" | "[" | "]" => break,
                v if v.starts_with('\\') || t.math || !short && !body => break,
                _ if body => words += 1,
                _ => {}
            }
            field.push(t.value);
        }
    }
    result
}

pub(super) fn fill(
    before: &str,
    old: &[Token<'_>],
    raw: &[Token<'_>],
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    entry: &str,
    hits: &mut [Option<usize>],
) {
    let Some(input) = files.get(entry) else {
        return;
    };
    if !before.contains("{amsart}") || !before.contains(r"\maketitle") {
        return;
    }
    let printed = active(before);
    let original = active(input);
    let target = names(old, |t| printed.contains(&t.offset));
    let source = names(raw, |t| {
        leaves[t.leaf].path == entry && original.contains(&t.offset)
    });
    for (field, at) in target {
        if let (Some(i), Some(&Some(j))) = (at, source.get(&field)) {
            for k in 0..field.len() {
                hits[i + k] = Some(j + k);
            }
        }
    }
}

#[test]
fn distinguish_a_name_from_the_same_words_in_notes_and_macro_bodies() {
    let tex = r"\documentclass{amsart}
\newcommand{\unused}{\author[C. Hill]{Carla Hill}}
\author[A. West]{Alice West}
\thanks{Carla Hill}
\iffalse\author[C. Hill]{Carla Hill}\fi
\author[C. Hill]{Carla Hill$^2$}
\begin{document}
\maketitle";
    let printed = r"\documentclass{amsart}
\begin{document}
\author[C. Hill]{Carla Hill$ \text{}^{2} $}
\maketitle";
    let locate = |input: &str| {
        let old = super::tokens(printed, true).unwrap();
        let raw = super::tokens(input, true).unwrap();
        let mut hits = vec![None; old.len()];
        let path = "main.tex";
        let files = BTreeMap::from([(path.to_owned(), input.to_owned())]);
        let leaves = [Leaf {
            path: path.to_owned(),
            start: 0,
            end: input.len(),
        }];
        fill(printed, &old, &raw, &files, &leaves, path, &mut hits);
        hits[old.iter().position(|t| t.value == "Carla").unwrap()].map(|i| raw[i].offset)
    };
    assert_eq!(locate(tex), tex.rfind("Carla Hill"));
    assert_eq!(locate(&tex.replace(r"\iffalse", r"\iftrue")), None);
}
