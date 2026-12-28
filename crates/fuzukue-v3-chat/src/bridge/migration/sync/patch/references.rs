//! Select the whole reference in both editors, even if the two command
//! names and delimiters differ. This is for navigation only. A label found
//! elsewhere in the document is not evidence for this particular occurrence.
use super::super::super::{normalize::math_link_targets, syntax::group};
use super::{math_links, BTreeMap, Leaf, Token};
use serde_json::Value;
use std::collections::BTreeSet;

struct Call<'a> {
    label: &'a str,
    end: &'a str,
    // The prefix ends just before the normalized label.
    prefixes: &'static [&'static str],
    caption: Option<&'a str>,
}

fn call<'a>(name: &str, tail: &'a str, forms: &BTreeSet<(&str, bool)>) -> Option<Call<'a>> {
    let tail = tail.trim_start();
    let star = tail.starts_with('*');
    let prefixes: &'static [&'static str] = match name {
        "eqref" if !star => &[r#"\eqnum(""#, r"\paren_ref:"],
        "myref" => &[r#"\eqnum(""#, r"\paren_ref:", r"\number_ref:"],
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
        "label" => &[r#"\label(""#],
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
                end,
                prefixes,
                caption: Some(caption),
            });
        }
    };
    let (label, end) = group(tail.strip_prefix('*').unwrap_or(tail))?;
    Some(Call {
        label,
        end,
        prefixes,
        caption: None,
    })
}

impl Call<'_> {
    fn destination(&self, draft: &str, at: usize, name: &str) -> Option<(usize, usize)> {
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
    let labels = math_link_targets(report);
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
        let left = found.label.as_ptr().addr() - source.as_ptr().addr();
        let right = left + found.label.len();
        let end = found.end.as_ptr().addr() - source.as_ptr().addr();
        // A literal token in this same key must already correspond to
        // a literal token inside the expected destination's key.
        let first = pairs.partition_point(|&(a, _)| a <= i);
        for &(a, at) in &pairs[first..] {
            let other = input[a];
            if other.leaf != token.leaf || other.offset >= right {
                break;
            }
            if other.offset < left {
                continue;
            }
            if let Some((start, stop)) = found.destination(draft, output[at].offset, name) {
                record(token.leaf, [token.offset, end, start, stop]);
                break;
            }
        }
    }
}
