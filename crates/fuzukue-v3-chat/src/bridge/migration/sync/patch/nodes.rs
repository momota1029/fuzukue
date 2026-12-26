//! A sketch puts the paths first, then the pins. Long pictures therefore
//! break the text alignment, even for a two-word label. Use the literal
//! node arguments as extra anchors, never the caption or the nth occurrence.
use super::{BTreeMap, Token};

type Labels<'a> = BTreeMap<Vec<&'a str>, Option<Vec<usize>>>;

fn label<'a>(tokens: &[Token<'a>], index: usize, tex: bool) -> Option<(Vec<&'a str>, Vec<usize>)> {
    let (open, close) = if tex { ("{", "}") } else { ("[", "]") };
    let leaf = tokens[index].leaf;
    let mut args = tokens
        .iter()
        .copied()
        .enumerate()
        .skip(index + 1)
        .take(256)
        .take_while(|(_, t)| t.leaf == leaf);
    loop {
        let (_, token) = args.next()?;
        match token.value {
            text if text == open => break,
            "at" if tex => continue,
            "[" if tex => skip(&mut args, "[", "]")?,
            "(" => skip(&mut args, "(", ")")?,
            _ => return None,
        }
    }
    let mut key = vec![];
    let mut literal = vec![];
    while let Some((i, token)) = args.next() {
        match token.value {
            text if text == close => return (!literal.is_empty()).then_some((key, literal)),
            // A tie in "arm~$2$" becomes a no-break space. Keep the
            // index in the key, but don't authorize a math edit here.
            "~" if tex => continue,
            "$" => {
                let (_, number) = args.next()?;
                let (_, end) = args.next()?;
                if !number.value.bytes().all(|c| c.is_ascii_digit()) || end.value != "$" {
                    return None;
                }
                key.extend(["$", number.value, "$"]);
            }
            "{" | "}" | "[" | "]" | "$$" => return None,
            text if token.math || text.starts_with('\\') => return None,
            text => {
                key.push(text);
                literal.push(i);
            }
        }
    }
    None
}

fn skip<'a>(
    args: &mut impl Iterator<Item = (usize, Token<'a>)>,
    open: &str,
    close: &str,
) -> Option<()> {
    let mut depth = 1;
    for (_, t) in args {
        if t.value == open {
            depth += 1;
        } else if t.value == close {
            depth -= 1;
            if depth == 0 {
                return Some(());
            }
        }
    }
    None
}

fn labels<'a>(tokens: &[Token<'a>], tex: bool) -> Labels<'a> {
    let mut labels = Labels::new();
    let mut picture = None;
    let tikz = ["{", "tikzpicture", "}"];
    for (i, token) in tokens.iter().enumerate() {
        if tex {
            match token.value {
                r"\begin" | r"\end" if tokens[i + 1..].iter().take(3).map(|t| t.value).eq(tikz) => {
                    picture = (token.value == r"\begin").then_some(token.leaf);
                    continue;
                }
                "node" | r"\node" if picture == Some(token.leaf) => (),
                _ => continue,
            }
        } else if token.value != r"\pin" || tokens.get(i + 1).is_none_or(|t| t.value != "(") {
            continue;
        }
        if let Some((key, positions)) = label(tokens, i, tex) {
            labels
                .entry(key)
                .and_modify(|x| *x = None)
                .or_insert(Some(positions));
        }
    }
    labels
}

pub(super) fn anchors(raw: &[Token<'_>], draft: &[Token<'_>]) -> Vec<(usize, usize)> {
    let pins = labels(draft, false);
    if pins.is_empty() {
        return vec![];
    }
    let mut matches = vec![];
    for (key, node) in labels(raw, true) {
        if let (Some(src), Some(Some(dest))) = (node, pins.get(&key)) {
            matches.extend(src.into_iter().zip(dest.iter().copied()));
        }
    }
    matches
}

// The span builder and macro lookup both need increasing indices in
// both streams. Only fill genuine holes between the existing anchors.
pub(super) fn fill(pairs: &mut Vec<(usize, usize)>, mut extra: Vec<(usize, usize)>) {
    extra.sort_unstable();
    let n = pairs.len();
    for (a, b) in extra {
        let i = pairs[..n].partition_point(|p| p.0 < a);
        if (i == 0 || pairs[i - 1].1 < b)
            && (i == n || (a < pairs[i].0 && b < pairs[i].1))
            && (pairs.len() == n || pairs.last().unwrap().1 < b)
        {
            pairs.push((a, b));
        }
    }
    if pairs.len() > n {
        pairs.sort();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tokens;
    use super::*;

    #[test]
    fn only_match_unique_literal_node_text_in_one_leaf() {
        let mut raw = tokens(
            r"\node{outside}
            \begin{tikzpicture}
            \node (A) at (0,0) {First~$1$};
            \node at (1,0) {First~$2$};
            \node {repeat}; \node {repeat}; \node {same};
            \node {split}; \node {\emph{text}};
            \end{tikzpicture}",
            true,
        )
        .unwrap();
        let draft = tokens(
            r"\sketch(){\pin((0,0))[First $ 2 $]
            \pin()[repeat]\pin()[same]\pin()[same]\pin()[outside]
            \pin()[text]\pin()[split]}",
            false,
        )
        .unwrap();
        let i = raw.iter().position(|t| t.value == "split").unwrap();
        raw[i].leaf = 1;
        let pairs = anchors(&raw, &draft);
        assert_eq!(pairs.len(), 1);
        let (a, b) = pairs[0];
        assert_eq!((raw[a].value, draft[b].value), ("First", "First"));
        assert_eq!(raw[a + 3].value, "2");
    }

    #[test]
    fn adding_labels_never_overwrites_or_crosses_existing_spans() {
        let mut pairs = vec![(3, 5), (7, 8)];
        fill(
            &mut pairs,
            vec![(6, 6), (5, 7), (0, 2), (3, 4), (2, 5), (7, 8), (9, 6)],
        );
        assert_eq!(pairs, [(0, 2), (3, 5), (5, 7), (7, 8)]);
    }
}
