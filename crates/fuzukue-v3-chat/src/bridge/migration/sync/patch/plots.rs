//! A rendered chart can have hundreds of coordinates for one edit.
//! Replace only the corresponding measured value in the author's TeX.
//! The complete regenerated draft is checked again before any write.
use super::super::super::{
    normalize::{Coordinates, Curve},
    syntax::{command, fields, group, opaque, option},
};
use super::{BTreeMap, Leaf, Patch};
use std::collections::BTreeSet;

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
enum Kind {
    Function,
    Points,
    Legend,
    Axis,
}

fn caption(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 120
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || " .,:;()/+!?-".contains(c))
}

// Return slices of the actual manuscript so that all other edits
// (including other values on the same line) stay in the ordinary diff.
fn parts(s: &str) -> impl Iterator<Item = (Kind, &str)> {
    let mut offset = 0;
    s.split_inclusive('\n').filter_map(move |line| {
        let start = offset;
        offset += line.len();
        let line = line.trim();
        if line.starts_with("paint(")
            && (line.contains(", graph(frame, ") || line.contains(", graph_on(frame, "))
        {
            let (_, expr) = line.split_once(r"\x -> ")?;
            return Some((Kind::Function, expr.strip_suffix("))")?));
        }
        if (line.starts_with("paint(") && line.contains("series(frame, ["))
            || (line.starts_with("scatter(") && line.contains(", frame, ["))
        {
            let item = &s[start..];
            let (_, points) = item[..item.floor_char_boundary(32768)].split_once('[')?;
            return Some((Kind::Points, points.split_once(']')?.0));
        }
        let (kind, text) = if line.starts_with("line_key(") || line.starts_with("dot_key(") {
            (Kind::Legend, line.split_once(", \"")?.1)
        } else if line.starts_with("numeric_axis(") || line.starts_with("plot_axis(") {
            (Kind::Axis, line.split_once("label = \"")?.1)
        } else {
            return None;
        };
        let (value, _) = text.split_once('"')?;
        caption(value).then_some((kind, value))
    })
}

fn offset(s: &str, fragment: &str) -> usize {
    fragment.as_ptr().addr() - s.as_ptr().addr()
}

type Key = (Kind, String);

struct Plan<'a> {
    edits: BTreeMap<Key, &'a str>,
    found: BTreeSet<Key>,
    patches: Vec<Patch>,
}

impl Plan<'_> {
    fn visit(&mut self, leaf: &Leaf, source: &str, kind: Kind, raw: &str) -> Option<()> {
        // A dollar-delimited variable can stay a variable. Never replace
        // macros or compound mathematical labels with their printed text.
        let math = matches!(kind, Kind::Legend | Kind::Axis)
            && raw.starts_with('$')
            && raw.ends_with('$')
            && raw.len() == 3;
        let raw = if math { &raw[1..2] } else { raw };
        let mut curve = None;
        let mut points = None;
        let value = match kind {
            Kind::Function => {
                let Some(f) = Curve::read(raw) else {
                    return Some(());
                };
                let value = f.code.clone();
                curve = Some(f);
                value
            }
            Kind::Points => {
                let Some(p) = Coordinates::tex(raw) else {
                    return Some(());
                };
                let value = p.key();
                points = Some(p);
                value
            }
            _ if caption(raw) => raw.to_owned(),
            _ => return Some(()),
        };
        let key = (kind, value);
        let Some(&replacement) = self.edits.get(&key) else {
            return Some(());
        };
        // A repeated key in the source is not a unique destination.
        if !self.found.insert(key) {
            return None;
        }
        let changes = if let Some(curve) = curve {
            curve.edits(raw, replacement)?
        } else if let Some(points) = points {
            points.edits(replacement)?
        } else {
            if math
                && !(replacement.len() == 1 && replacement.as_bytes()[0].is_ascii_alphanumeric())
            {
                return None;
            }
            let start = offset(source, raw);
            let value = if kind == Kind::Axis
                && replacement.contains(',')
                && !source[..start].trim_end().ends_with('{')
            {
                format!("{{{replacement}}}")
            } else {
                replacement.to_string()
            };
            vec![(0..raw.len(), value)]
        };
        let at = offset(source, raw);
        for (range, text) in changes {
            self.patches.push(Patch {
                path: leaf.path.clone(),
                start: at + range.start,
                end: at + range.end,
                text,
            });
        }
        Some(())
    }

    fn scan(&mut self, leaf: &Leaf, source: &str) -> Option<()> {
        let mut s = source.get(leaf.start..leaf.end)?;
        if !s.contains(r"\begin{axis}") {
            return Some(());
        }
        let mut active = false;
        while !s.is_empty() {
            if let Some(t) = s.strip_prefix(r"\begin{tikzpicture}") {
                s = t;
            } else if let Some(t) = s.strip_prefix(r"\begin{axis}") {
                active = true;
                let (opts, rest) = option(t).unwrap_or(("", t));
                for field in fields(opts, ',')? {
                    let Some((key, value)) = field.split_once('=') else {
                        continue;
                    };
                    if matches!(key.trim(), "xlabel" | "ylabel") {
                        let value = value.trim();
                        let raw = group(value)
                            .filter(|(_, tail)| tail.is_empty())
                            .map_or(value, |(s, _)| s);
                        self.visit(leaf, source, Kind::Axis, raw.trim())?;
                    }
                }
                s = rest;
            } else if let Some(t) = s.strip_prefix(r"\end{axis}") {
                active = false;
                s = t;
            } else if let Some(t) = opaque(s) {
                s = t;
            } else if let Some((cmd, t)) = command(s) {
                s = t;
                if !active || !matches!(cmd, "addplot" | "addlegendentry") {
                    continue;
                }
                let t = option(t).map_or(t, |(_, tail)| tail).trim_start();
                let (kind, t) = if cmd == "addlegendentry" {
                    (Kind::Legend, t)
                } else if let Some(t) = t.strip_prefix("coordinates") {
                    (Kind::Points, t)
                } else {
                    (Kind::Function, t)
                };
                if let Some((raw, tail)) = group(t) {
                    self.visit(leaf, source, kind, raw.trim())?;
                    s = tail;
                }
            } else {
                s = &s[s.chars().next()?.len_utf8()..];
            }
        }
        Some(())
    }
}

pub(super) fn project(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
) -> Option<(String, Vec<Patch>)> {
    if !before.contains(r"\framed_plot(") {
        return None;
    }
    let mut plan = Plan {
        edits: BTreeMap::new(),
        found: BTreeSet::new(),
        patches: vec![],
    };
    let mut clean = String::with_capacity(after.len());
    let mut at = 0;
    // A coauthor may have inserted a paragraph above the chart.
    let mut previous = parts(before);
    for (next, replacement) in parts(after) {
        let (kind, value) = previous.next()?;
        if next != kind {
            return None;
        }
        if value == replacement {
            continue;
        }
        let key = match kind {
            Kind::Points => Coordinates::yumark(value)?.key(),
            _ => value.to_owned(),
        };
        if plan.edits.len() >= 128 || plan.edits.insert((kind, key), replacement).is_some() {
            return None;
        }
        let start = offset(after, replacement);
        clean.push_str(after.get(at..start)?);
        clean.push_str(value);
        at = start + replacement.len();
    }
    if plan.edits.is_empty() || previous.next().is_some() {
        return None;
    }
    clean.push_str(&after[at..]);
    for leaf in leaves {
        plan.scan(leaf, files.get(&leaf.path)?)?;
    }
    (plan.found.len() == plan.edits.len()).then_some((clean, plan.patches))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignore_examples_and_comments_but_never_guess_between_identical_plots() {
        let draft = "\\framed_plot(\n    numeric_axis(label = \"Mass\", 0, 1, [0.0, 1.0])\n)";
        let target = draft.replace("Mass", "Time");
        let chart = r"\begin{tikzpicture}\begin{axis}[ylabel={Mass}]\end{axis}\end{tikzpicture}";
        let prefix = format!("% {chart}\n\\begin{{verbatim}}\n{chart}\n\\end{{verbatim}}\n");
        let edits = |doc: String, next: &str| {
            let leaf = Leaf {
                path: "doc.tex".into(),
                start: 0,
                end: doc.len(),
            };
            let files = BTreeMap::from([(leaf.path.clone(), doc)]);
            project(draft, next, &files, &[leaf])
        };
        let doc = format!("{prefix}{chart}");
        let (same, patches) = edits(doc.clone(), &target).unwrap();
        assert_eq!(same, draft);
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].start, doc.rfind("Mass").unwrap());
        assert_eq!(patches[0].text, "Time");
        assert!(edits(format!("{doc}\n{chart}"), &target).is_none());
        assert!(edits(doc, &target.replace("Time", r"\emph{Time}")).is_none());
    }
}
