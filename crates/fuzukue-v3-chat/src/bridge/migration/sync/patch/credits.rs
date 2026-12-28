//! The AMS printer reorders the credits and may move the whole block
//! across \begin{document}. Monotone alignment can then discard every
//! word in a name or address. Anchor each unique literal declaration
//! by its command and content, never by author order or a surname.
use super::super::super::normalize::hook_credits;
use super::super::super::syntax::{command, document_commands, group};
use super::{BTreeMap, Leaf, Token};
use std::collections::BTreeSet;

fn active(text: &str) -> BTreeSet<usize> {
    let mut positions = BTreeSet::new();
    let mut record = |s: &str| {
        positions.insert(s.as_ptr().addr() - text.as_ptr().addr());
    };
    let mut input = text;
    for _ in 0..2 {
        let mut rest = None;
        for (s, name, tail) in document_commands(input) {
            match name {
                "title" | "author" | "address" | "email" | "thanks" | "subjclass" | "keywords" => {
                    record(s)
                }
                "AtBeginDocument" => {
                    if let Some(fields) = group(tail).and_then(|(s, _)| hook_credits(s)) {
                        for (field, _, _) in document_commands(fields) {
                            record(field);
                        }
                    }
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

// An address can cross the prose anchors when the printer moves it
// behind the classification and keywords. Add literal matches to the
// viewing map after monotone alignment, never to the patch input.
impl super::Positions {
    pub(in super::super) fn contacts(
        &mut self,
        draft: &str,
        files: &BTreeMap<String, String>,
        leaves: &[Leaf],
        entry: &str,
    ) {
        let Some(tex) = files.get(entry) else { return };
        if !(tex.contains(r"\address") || tex.contains(r"\email"))
            || !draft.lines().any(|line| line.starts_with("amsart("))
        {
            return;
        }
        let mut fields = BTreeMap::new();
        for i in active(tex) {
            let Some((role @ ("address" | "email"), args)) = command(&tex[i..]) else {
                continue;
            };
            let Some((body, _)) = group(args) else {
                continue;
            };
            let value = body.trim();
            if value.is_empty() || value.contains(['\r', '\n', '\\', '{', '}', '%']) {
                continue;
            }
            let a = value.as_ptr().addr() - tex.as_ptr().addr();
            fields
                .entry((role, value))
                .and_modify(|at| *at = None)
                .or_insert(Some(a));
        }
        let mut targets = BTreeMap::new();
        for line in draft.lines() {
            let Some((role, value)) = line.strip_prefix('\\').and_then(|s| s.split_once(": "))
            else {
                continue;
            };
            if !fields.contains_key(&(role, value)) {
                continue;
            }
            let c = value.as_ptr().addr() - draft.as_ptr().addr();
            targets
                .entry((role, value))
                .and_modify(|at| *at = None)
                .or_insert(Some(c));
        }
        for (key, target) in targets {
            let (Some(a), Some(c)) = (fields[&key], target) else {
                continue;
            };
            let (b, d) = (a + key.1.len(), c + key.1.len());
            let Some(i) = leaves
                .iter()
                .position(|l| l.path == entry && l.start <= a && b <= l.end)
            else {
                continue;
            };
            self.record(i, draft, c, d);
            let spans = self.spans.entry(entry.to_owned()).or_default();
            let k = spans.partition_point(|p| p[3] <= c);
            // Already aligned text is left alone, including any larger
            // runs merged by the generic spelling pass.
            if spans.get(k).is_none_or(|p| p[2] >= d) {
                spans.insert(k, [a, b, c, d]);
            }
        }
    }
}

type Names<'a> = BTreeMap<Vec<&'a str>, Option<usize>>;

fn names<'a>(tokens: &[Token<'a>], live: impl Fn(Token<'a>) -> bool) -> Names<'a> {
    let mut result = Names::new();
    for (i, &first) in tokens.iter().enumerate() {
        if first.math || !first.value.starts_with('\\') || !live(first) {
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
                    // The class adds a period to these fields if absent.
                    // Leave generated punctuation out of the byte range.
                    if t.value == "}"
                        && matches!(first.value, r"\thanks" | r"\subjclass" | r"\keywords")
                        && field.last() == Some(&".")
                    {
                        field.pop();
                    }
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
fn moved_contacts_require_one_reachable_declaration() {
    let source = r"\documentclass{amsart}
\newcommand{\unused}{\address{Main hall}}
\AtBeginDocument{\address{Main hall}\ifdraft\email{Unused}\fi}
\AtBeginDocument{\address{Main hall}\email{a@b.c}\keywords{Maps}\begin{abstract}Main hall\end{abstract}}
\begin{document}\maketitle";
    let projection = r"\documentclass{amsart}
\begin{document}\keywords{Maps.}\address{Main hall}\email{a@b.c}\maketitle";
    let locate = |input: &str| {
        let old = super::tokens(projection, true).unwrap();
        let raw = super::tokens(input, true).unwrap();
        let mut hits = vec![None; old.len()];
        let path = "paper.tex";
        let files = BTreeMap::from([(path.to_owned(), input.to_owned())]);
        let leaves = [Leaf {
            path: path.to_owned(),
            start: 0,
            end: input.len(),
        }];
        fill(projection, &old, &raw, &files, &leaves, path, &mut hits);
        ["Main", "Maps", "a"].map(|word| {
            hits[old.iter().position(|t| t.value == word).unwrap()].map(|i| raw[i].offset)
        })
    };
    assert_eq!(
        locate(source),
        [
            source.find(r"Main hall}\email"),
            source.find("Maps"),
            source.find("a@b.c")
        ]
    );
    let duplicate = source.replace(r"\keywords", r"\address{Main hall}\keywords");
    assert_eq!(locate(&duplicate)[0], None);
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
