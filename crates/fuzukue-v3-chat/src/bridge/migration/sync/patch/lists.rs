//! Match an enumitem override to the same list in the input. An inherited
//! option belongs on the edited environment, never on the shared \setlist.
//! Re-import still checks the complete project before a write.
use super::super::super::syntax::{command, document_commands, group, opaque, option};
use super::{BTreeMap, Leaf, Patch};

#[derive(Clone, Copy)]
struct List<'a> {
    kind: &'a str,
    // Empty slice immediately after \begin{...} if there were no brackets.
    brackets: &'a str,
}

pub(super) fn after_defaults(s: &str) -> Option<&str> {
    let s = s.trim_start();
    let s = s.strip_prefix('*').unwrap_or(s);
    group(option(s).map_or(s, |p| p.1)).map(|p| p.1)
}

fn lists(mut s: &str) -> Option<Vec<List<'_>>> {
    let mut result = vec![];
    while let Some(i) = s.find(['\\', '{', '%']) {
        s = &s[i..];
        if let Some(rest) = opaque(s) {
            s = rest;
        } else if s.starts_with('{') {
            // Ignore definitions, embedded examples and grouped arguments.
            s = group(s)?.1;
        } else {
            let (name, rest) = command(s)?;
            s = rest;
            if name != "begin" {
                continue;
            }
            let (kind, rest) = group(s)?;
            s = rest;
            if !matches!(kind, "enumerate" | "itemize" | "description") {
                continue;
            }
            let brackets = if let Some((body, tail)) = option(s) {
                let end = s.len() - tail.len();
                let raw = &s[end - body.len() - 2..end];
                s = tail;
                raw
            } else {
                if s.trim_start().starts_with('[') {
                    return None;
                }
                &s[..0]
            };
            result.push(List { kind, brackets });
        }
    }
    Some(result)
}

fn fields(brackets: &str) -> Option<BTreeMap<&str, &str>> {
    let mut out = BTreeMap::new();
    if !brackets.is_empty() {
        let body = &brackets[1..brackets.len() - 1];
        if body.contains('%') {
            return None;
        }
        for item in body.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (name, value) = item.split_once('=').unwrap_or((item, ""));
            let key = name.trim();
            if key.is_empty()
                || !key.bytes().all(|c| c.is_ascii_alphabetic() || c == b'*')
                || out.insert(key, value.trim()).is_some()
            {
                return None;
            }
        }
    }
    Some(out)
}

fn supported(key: &str, value: &str) -> bool {
    if key == "label" {
        let marker = value
            .strip_prefix(r"\textup{")
            .and_then(|v| v.strip_suffix('}'))
            .unwrap_or(value);
        return matches!(
            marker,
            r"(\roman*)"
                | r"(\Roman*)"
                | r"(\alph*)"
                | r"(\Alph*)"
                | r"(\arabic*)"
                | r"\arabic*)"
                | r"\arabic*."
                | r"\alph*."
                | r"\Alph*."
        );
    }
    if key == "start" {
        return value
            .parse::<u32>()
            .is_ok_and(|n| (1..=100000).contains(&n));
    }
    if !matches!(key, "itemsep" | "leftmargin" | "topsep") {
        return false;
    }
    let (v, max) = if let Some(v) = value.strip_suffix("em") {
        (v, 50.)
    } else if let Some(v) = value.strip_suffix("pt") {
        (v, 500.)
    } else {
        return false;
    };
    let v = v.trim_end();
    v.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        && v.parse::<f32>().is_ok_and(|n| (0.0..=max).contains(&n))
}

fn offset(text: &str, value: &str) -> usize {
    value.as_ptr().addr() - text.as_ptr().addr()
}

fn local(before: &str, after: &str, source: &str) -> Option<String> {
    let old = fields(before)?;
    let new = fields(after)?;
    let here = fields(source)?;
    // Do not guess what a deletion would inherit or change the continuation
    // of a series. Other structural edits can use the ordinary token patch.
    if old.keys().any(|k| !new.contains_key(k))
        || here
            .keys()
            .any(|&k| matches!(k, "resume" | "resume*" | "series"))
    {
        return None;
    }
    let mut replace = vec![];
    let mut insert = vec![];
    for (&key, &value) in &new {
        if old.get(key).copied() == Some(value) {
            continue;
        }
        if !supported(key, value) {
            return None;
        }
        if let Some(&raw) = here.get(key) {
            if !supported(key, raw) {
                return None;
            }
            let at = offset(source, raw);
            replace.push((at..at + raw.len(), value));
        } else {
            insert.push(format!("{key}={value}"));
        }
    }
    let mut text = source.to_owned();
    replace.sort_by_key(|(r, _)| r.start);
    for (r, value) in replace.into_iter().rev() {
        text.replace_range(r, value);
    }
    if !insert.is_empty() {
        if text.is_empty() {
            text = "[]".into();
        }
        let sep = if here.is_empty() || text[..text.len() - 1].trim_end().ends_with(',') {
            ""
        } else {
            ","
        };
        text.insert_str(text.len() - 1, &format!("{sep}{}", insert.join(",")));
    }
    (text != source).then_some(text)
}

pub(super) fn project(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    entry: &str,
) -> Option<(String, Vec<Patch>)> {
    if !after.contains("itemsep=")
        && !after.contains("leftmargin=")
        && !after.contains("topsep=")
        && !after.contains("start=")
        && !after.contains("label=")
    {
        return None;
    }
    let old = lists(before)?;
    let new = lists(after)?;
    if old.len() != new.len() || !old.iter().zip(&new).any(|(a, b)| a.brackets != b.brackets) {
        return None;
    }
    let mut original = vec![];
    for leaf in leaves {
        let source = files.get(&leaf.path)?.get(leaf.start..leaf.end)?;
        for list in lists(source)? {
            original.push((leaf, list));
        }
    }
    if original.len() != old.len() {
        return None;
    }
    let mut edits = vec![];
    let mut remaining = String::new();
    let mut cursor = 0;
    let mut needs_package = false;
    for ((a, b), (leaf, raw)) in old.iter().zip(new).zip(original) {
        if a.kind != b.kind || a.kind != raw.kind {
            return None;
        }
        if a.brackets == b.brackets {
            continue;
        }
        let text = local(a.brackets, b.brackets, raw.brackets)?;
        needs_package |= raw.brackets.is_empty();
        let start = offset(files.get(&leaf.path)?, raw.brackets);
        edits.push(Patch {
            path: leaf.path.clone(),
            start,
            end: start + raw.brackets.len(),
            text,
        });
        let at = offset(after, b.brackets);
        remaining.push_str(&after[cursor..at]);
        remaining.push_str(a.brackets);
        cursor = at + b.brackets.len();
    }
    remaining.push_str(&after[cursor..]);
    if needs_package {
        let input = files.get(entry)?;
        // An environment with no optional argument in the original may
        // only acquire one when enumitem is already available there.
        if !document_commands(input).any(|(_, cmd, t)| {
            matches!(cmd, "usepackage" | "RequirePackage")
                && group(option(t).map_or(t, |(_, rest)| rest))
                    .is_some_and(|(names, _)| names.split(',').any(|s| s.trim() == "enumitem"))
        }) {
            return None;
        }
    }
    Some((remaining, edits))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(input: &str, before: &str, after: &str) -> Option<(String, String)> {
        let path = "main.tex".to_string();
        let files = BTreeMap::from([(path.clone(), input.to_owned())]);
        let leaf = Leaf {
            path: path.clone(),
            start: 0,
            end: input.len(),
        };
        let (remaining, edits) = project(before, after, &files, &[leaf], &path)?;
        let mut s = input.to_owned();
        for edit in edits.into_iter().rev() {
            s.replace_range(edit.start..edit.end, &edit.text);
        }
        Some((remaining, s))
    }

    #[test]
    fn default_list_lengths_never_supply_a_literal_item_edit() {
        for raw in [
            r"\setlist{itemsep=3pt}",
            r"\setlist*[enumerate,2]{label={(\alph*)},itemsep=3pt}",
            "\\setlist % scope\r\n[enumerate] % defaults\r\n{topsep=5pt, itemsep=3pt}",
        ] {
            let tex = format!("{raw}\nNext");
            let tokens = super::super::tokens(&tex, true).unwrap();
            assert_eq!(tokens.len(), 2);
            assert_eq!(tokens[0].value, raw);
            assert_eq!(tokens[1].value, "Next");
        }
    }

    #[test]
    fn explicit_list_settings_override_the_shared_preamble_only_locally() {
        let raw = r"\usepackage{amsmath,enumitem}
\setlist[enumerate]{itemsep=.25em}
% \begin{enumerate}
\newcommand{\example}{\begin{enumerate}}
\begin{document}
\begin{enumerate}\item First\end{enumerate}
\begin{enumerate}[label=\textup{(\roman*)}, topsep = .4em ]\item Second\end{enumerate}
";
        let old = r"\begin{enumerate}[itemsep=0.25em]\item First\end{enumerate}
\begin{enumerate}[label=\textup{(\roman*)},topsep=0.4em,itemsep=0.25em]\item Second\end{enumerate}";
        let new = old
            .replacen("0.25em", "0.5em", 1)
            .replace("0.4em", "0.75em")
            .replace("Second", "Last");
        let (remaining, text) = changed(raw, old, &new).unwrap();
        assert_eq!(remaining, old.replace("Second", "Last"));
        assert_eq!(
            text,
            raw.replace(
                r"\begin{enumerate}\item",
                r"\begin{enumerate}[itemsep=0.5em]\item"
            )
            .replace(".4em", "0.75em")
        );
    }

    #[test]
    fn label_face_edits_touch_only_the_counter_pattern() {
        let a = r"[label=(\alph*)]";
        let b = r"[label=\textup{(\alph*)}]";
        let raw = r"[ label = (\alph*) , topsep=.4em ]";
        let edited = r"[ label = \textup{(\alph*)} , topsep=.4em ]";
        assert_eq!(local(a, b, raw).as_deref(), Some(edited));
        assert_eq!(local(b, a, edited).as_deref(), Some(raw));
        assert_eq!(local(a, b, "[]").as_deref(), Some(b));
        assert!(local(a, r"[label=\textup{\unknown}]", raw).is_none());
        assert!(local(a, b, r"[label=\custom]").is_none());
    }

    #[test]
    fn lists_decline_ambiguous_or_unsupported_overrides() {
        let a = r"\begin{itemize}[itemsep=0.25em]";
        let b = r"\begin{itemize}[itemsep=0.75em]";
        for raw in [
            r"\begin{itemize}",
            r"\begin{itemize}[itemsep=\length]",
            r"\begin{itemize}[itemsep=.25em,itemsep=.25em]",
            r"\begin{enumerate}[]",
            r"\begin{itemize}[resume]",
            r"\begin{itemize}[]\begin{itemize}[]",
        ] {
            assert!(changed(raw, a, b).is_none(), "{raw}");
        }
        assert!(local("[topsep=2em]", "[topsep=NaNem]", "[]").is_none());
        assert!(local("[topsep=2em]", "[]", "[topsep=2em]").is_none());
    }
}
