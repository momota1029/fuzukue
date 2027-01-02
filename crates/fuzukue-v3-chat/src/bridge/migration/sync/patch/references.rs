//! Select the whole reference in both editors, even if the two command
//! names and delimiters differ. A label found elsewhere in the document
//! is not evidence for this particular occurrence.
use super::super::super::{
    normalize::math_link_targets,
    syntax::{command, group, option},
};
use super::{math_links, BTreeMap, Leaf, Token};
use serde_json::Value;
use std::collections::BTreeSet;

mod slides;
pub(super) use slides::project;

struct Call<'a> {
    label: &'a str,
    outer: Option<&'a str>,
    end: &'a str,
    // The prefix ends just before the normalized label.
    prefixes: &'static [&'static str],
    caption: Option<&'a str>,
}

fn targets(report: &Value) -> BTreeMap<&str, Option<(&str, &str)>> {
    // The math index covers equations inside a frame. A prose reference
    // can also name the frame itself, with a different counter.
    let mut labels = math_link_targets(report);
    for item in report["items"].as_array().into_iter().flatten() {
        if item["kind"] != "frame" {
            continue;
        }
        if let Some(label) = item["label"].as_str() {
            let name = item["target"].as_str().filter(|s| {
                !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            });
            labels
                .entry(label)
                .and_modify(|v| *v = None)
                .or_insert(name.map(|n| (n, "frame")));
        }
    }
    labels
}

// A page link exported by Beamer contains the same key twice. Only
// collapse a single number with its own destination, never a caption.
fn linked_number(tail: &str) -> Option<Call<'_>> {
    let (key, tail) = option(tail)?;
    let (body, end) = group(tail)?;
    let (cmd, args) = command(body.trim())?;
    let prefixes: &'static [&'static str] = match cmd {
        "pageref" => &[r"\page_ref:"],
        "ref" => &[r"\ref:", r"\number_ref:"],
        _ => return None,
    };
    let (label, rest) = group(args.strip_prefix('*')?)?;
    (label == key && rest.is_empty()).then_some(Call {
        label,
        outer: Some(key),
        end,
        prefixes,
        caption: None,
    })
}

fn call<'a>(name: &str, tail: &'a str, forms: &BTreeSet<(&str, bool)>) -> Option<Call<'a>> {
    let tail = tail.trim_start();
    if name == "hyperref" {
        if let Some(link) = linked_number(tail) {
            return Some(link);
        }
    }
    let star = tail.starts_with('*');
    let prefixes: &'static [&'static str] = match name {
        "eqref" if !star => &[r#"\eqnum(""#, r"\paren_ref:"],
        "myref" => &[r#"\eqnum(""#, r"\paren_ref:", r"\number_ref:"],
        "atpage" => &[r"\linked_page:", r"\page_ref:"],
        "cref" | "Cref" | "autoref" => &[r#"\eqnum(""#, r#"\refnum(""#, r"\ref:"],
        "ref" if star => &[
            r#"\refnum_plain(""#,
            r#"\refnum_plain(text=true, ""#,
            r"\plain_ref:",
            r"\number_ref:",
        ],
        "ref" => &[
            r#"\refnum(""#,
            r#"\refnum(text=true, ""#,
            r"\ref:",
            r"\number_ref:",
        ],
        "pageref" if star => &[r"\page_number:", r"\pageref:"],
        "pageref" => &[r"\pageref:", r"\page_ref:"],
        "label" => &[r#"\label(""#, r#"\slide_label(""#],
        _ => {
            let prefixes: &'static [&'static str] = match (
                forms.contains(&(name, false)),
                forms.contains(&(name, true)),
            ) {
                (true, false) => &[r#"\mathlink(""#],
                (false, true) => &[r#"\mathlink(page=true, ""#],
                _ => return None,
            };
            let (label, caption, end) = math_links::arguments(name, tail)?;
            return Some(Call {
                label,
                outer: None,
                end,
                prefixes,
                caption: Some(caption),
            });
        }
    };
    let (label, end) = group(tail.strip_prefix('*').unwrap_or(tail))?;
    Some(Call {
        label,
        outer: None,
        end,
        prefixes,
        caption: None,
    })
}

// Either copy of the label can align with the original macro argument.
// Select the full caption only when both targets still agree.
fn styled_number(draft: &str, at: usize, name: &str, cmd: &str) -> Option<(usize, usize)> {
    let (middle, close) = match cmd {
        "myref" => (r#"")[\sans_serif[(\plain_ref:"#, ";)]]"),
        "atpage" => (r#"")[\sans_serif[p.\page_number:"#, ";]]"),
        _ => return None,
    };
    let open = r#"\link_to(""#;
    let from =
        draft.ceil_char_boundary(at.saturating_sub(open.len() + 2 * name.len() + middle.len()));
    let start = from + draft[from..at].rfind(open)?;
    let outer = start + open.len();
    let inner = outer + name.len() + middle.len();
    if !(outer..outer + name.len()).contains(&at) && !(inner..inner + name.len()).contains(&at) {
        return None;
    }
    let rest = draft[outer..]
        .strip_prefix(name)?
        .strip_prefix(middle)?
        .strip_prefix(name)?
        .strip_prefix(close)?;
    Some((start, draft.len() - rest.len()))
}

impl Call<'_> {
    fn destination(&self, draft: &str, at: usize, name: &str, cmd: &str) -> Option<(usize, usize)> {
        if let Some(span) = styled_number(draft, at, name, cmd) {
            return Some(span);
        }
        let prior = &draft[draft.ceil_char_boundary(at.saturating_sub(320))..at];
        let start = at - (prior.len() - prior.rfind('\\')?);
        let text = &draft[start..];
        for &prefix in self.prefixes {
            let Some(rest) = text.strip_prefix(prefix).and_then(|s| s.strip_prefix(name)) else {
                continue;
            };
            let key = start + prefix.len();
            if !(key..key + name.len()).contains(&at) {
                return None;
            }
            let end = if let Some(caption) = self.caption {
                rest.strip_prefix(r#"", ""#)?
                    .strip_prefix(caption)?
                    .strip_prefix(r#"")"#)?
            } else if prefix.ends_with(':') {
                rest.strip_prefix(';')?
            } else {
                rest.strip_prefix(r#"")"#)?
            };
            return Some((start, draft.len() - end.len()));
        }
        None
    }
}

pub(super) fn anchors(
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    report: &Value,
    tokens: (&[Token<'_>], &[Token<'_>]),
    draft: &str,
    pairs: &[(usize, usize)],
    mut record: impl FnMut(usize, [usize; 4]),
) {
    let (input, output) = tokens;
    let labels = targets(report);
    if labels.is_empty() {
        return;
    }
    let forms = report["project"]["math_link_commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| Some((f[0].as_str()?, f[1].as_bool()?)))
        .collect::<BTreeSet<_>>();
    for (i, token) in input.iter().enumerate() {
        let Some(cmd) = token.value.strip_prefix('\\') else {
            continue;
        };
        let leaf = &leaves[token.leaf];
        let source = &files[&leaf.path];
        let tail =
            &source[token.end()..source.floor_char_boundary(leaf.end.min(token.end() + 2048))];
        let Some(found) = call(cmd, tail, &forms) else {
            continue;
        };
        let key = found.label.trim();
        let primary = report["project"]["label_aliases"]
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or(key);
        let Some(Some((name, _))) = labels.get(primary) else {
            continue;
        };
        let range = |s: &str| {
            let start = s.as_ptr().addr() - source.as_ptr().addr();
            start..start + s.len()
        };
        let inner = range(found.label);
        let outer = found.outer.map(range);
        let end = found.end.as_ptr().addr() - source.as_ptr().addr();
        // A literal token in this same key must already correspond to
        // a literal token inside the expected destination's key.
        // Either copy may be the aligned one. If they point at two
        // different references, neither is an unambiguous selection.
        let mut hit = None;
        let first = pairs.partition_point(|&(a, _)| a <= i);
        for &(a, at) in &pairs[first..] {
            let other = input[a];
            if other.leaf != token.leaf || other.offset >= inner.end {
                break;
            }
            if !inner.contains(&other.offset)
                && !outer.as_ref().is_some_and(|r| r.contains(&other.offset))
            {
                continue;
            }
            if let Some(span) = found.destination(draft, output[at].offset, name, cmd) {
                if hit.replace(span).is_some_and(|old| old != span) {
                    hit = None;
                    break;
                }
            }
        }
        if let Some((start, stop)) = hit {
            record(token.leaf, [token.offset, end, start, stop]);
        }
    }
}

#[test]
fn styled_number_selects_the_whole_link_from_either_key() {
    for (cmd, caption, old) in [
        (
            "myref",
            r"\sans_serif[(\plain_ref:eq_first;)]",
            r"\number_ref:eq_first;",
        ),
        (
            "atpage",
            r"\sans_serif[p.\page_number:eq_first;]",
            r"\linked_page:eq_first;",
        ),
    ] {
        let call = call(cmd, "{eq:first}", &BTreeSet::new()).unwrap();
        let link = format!(r#"\link_to("eq_first")[{caption}]"#);
        let text = format!("参照 {link}、{old}");
        let start = text.find(&link).unwrap();
        let span = (start, start + link.len());
        for (at, _) in text[..span.1].match_indices("eq_first") {
            assert_eq!(call.destination(&text, at + 3, "eq_first", cmd), Some(span));
        }
        let edited = text.replacen("eq_first", "eq_other", 1);
        let at = edited.find("eq_first").unwrap();
        assert_eq!(call.destination(&edited, at, "eq_first", cmd), None);
        assert_eq!(
            call.destination(&text, text.rfind("eq_first").unwrap(), "eq_first", cmd),
            Some((text.len() - old.len(), text.len()))
        );
    }
}
