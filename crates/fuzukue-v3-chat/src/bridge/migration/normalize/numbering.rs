//! The article class normally restarts equation numbers at each section.
//! Keep global article numbers and literal AMS tags on the same display
//! as their anchors. Resolve references inside math after all forward
//! definitions have been seen, without rewriting quoted prose.
mod links;
use super::{finish::Change, group, strip_comments, BTreeMap, Document};
pub(in crate::bridge::migration) use links::targets as math_link_targets;
use serde_json::Value;

struct Tag {
    value: String,
    parens: bool,
}

// Ignore comments, escaped control sequences and longer macro names.
pub(super) fn suppressed(mut s: &str) -> bool {
    if !s.contains(r"\notag") && !s.contains(r"\nonumber") {
        return false;
    }
    while let Some(at) = s.find(['\\', '%']) {
        s = &s[at..];
        if let Some(tail) = super::opaque(s) {
            s = tail;
        } else if let Some((cmd, tail)) = super::command(s) {
            if matches!(cmd, "notag" | "nonumber") {
                return true;
            }
            s = tail;
        } else {
            break;
        }
    }
    false
}

// AMS accepts a starred form with no surrounding parentheses. Keep
// comments, control symbols and commands such as \tagform@ out of it.
pub(super) fn tag(mut s: &str) -> Option<(&str, bool)> {
    if !s.contains(r"\tag") {
        return None;
    }
    loop {
        s = &s[s.find(['\\', '%'])?..];
        if let Some(tail) = super::opaque(s) {
            s = tail;
            continue;
        }
        let (cmd, tail) = super::command(s)?;
        if cmd == "tag" {
            let tail = tail.trim_start();
            let star = tail.strip_prefix('*');
            let (value, _) = group(star.unwrap_or(tail))?;
            return Some((value, star.is_none()));
        }
        s = tail;
    }
}

// The visible number and the target of an equation reference survive
// simple formatting wrappers. No user commands run during this pass.
fn tag_text(mut value: &str) -> &str {
    for _ in 0..8 {
        let input = value.trim();
        if let Some((inner, "")) = group(input) {
            value = inner;
            continue;
        }
        let Some((cmd, rest)) = super::command(input) else {
            break;
        };
        match cmd {
            "color" | "textcolor" => {
                let Some((_, tail)) = group(super::skip_option(rest)) else {
                    break;
                };
                if cmd == "textcolor" {
                    let Some((inner, "")) = group(tail) else {
                        break;
                    };
                    value = inner;
                } else {
                    value = tail;
                }
            }
            "mathrm" | "text" | "textrm" | "textbf" | "mathbf" => {
                let Some((inner, "")) = group(rest) else {
                    break;
                };
                value = inner;
            }
            _ => break,
        }
    }
    value
}

/// A printed AMS tag can mix a literal prefix and a short math atom
/// (e.g. BI$_1$). Keep the same visible value for the display, forward
/// references and an external source. Never evaluate arbitrary TeX here.
pub(super) fn literal_tag(input: &str) -> Option<String> {
    fn subscript(digits: &str, result: &mut String) -> Option<()> {
        if digits.is_empty() || !digits.bytes().all(|d| d.is_ascii_digit()) {
            return None;
        }
        for digit in digits.bytes() {
            result.push(char::from_u32(0x2080 + u32::from(digit - b'0'))?);
        }
        Some(())
    }

    if input.len() > 1024 {
        return None;
    }
    let mut rest = tag_text(input).trim();
    let mut result = String::new();
    while !rest.is_empty() {
        let head = rest.find(['$', '\\']).unwrap_or(rest.len());
        result.push_str(&rest[..head]);
        rest = &rest[head..];
        if rest.is_empty() {
            break;
        }
        let (atom, tail) = if let Some(s) = rest.strip_prefix('$') {
            s.split_once('$')?
        } else if let Some(s) = rest.strip_prefix(r"\(") {
            s.split_once(r"\)")?
        } else if let Some(s) = rest.strip_prefix(r"\ensuremath") {
            group(s)?
        } else if let Some(s) = rest.strip_prefix(r"\textsubscript") {
            let (digits, tail) = group(s)?;
            subscript(digits, &mut result)?;
            rest = tail;
            continue;
        } else {
            return None;
        };
        let atom = tag_text(atom).trim();
        if atom == r"\ast" || atom == "∗" {
            result.push('∗');
        } else if !atom.is_empty() && atom.bytes().all(|b| b == b'*') {
            result.extend(std::iter::repeat_n('∗', atom.len()));
        } else {
            let (base, index) = atom
                .split_once('_')
                .map_or((atom, None), |(b, i)| (b, Some(i)));
            if atom.is_empty() || !base.chars().all(char::is_alphanumeric) {
                return None;
            }
            result.push_str(base);
            if let Some(index) = index {
                let digits = match group(index) {
                    Some((digits, "")) => digits,
                    None if index.len() == 1 => index,
                    _ => return None,
                };
                subscript(digits, &mut result)?;
            }
        }
        rest = tail;
    }
    (!result.trim().is_empty()
        && result.len() <= 128
        && result
            .chars()
            .all(|c| c.is_alphanumeric() || ".-+*∗: ,/[]()'′".contains(c)))
    .then_some(result)
}

#[test]
fn literal_math_tags_allow_only_plain_characters_and_small_atoms() {
    for (raw, text) in [
        (r"$*$", "∗"),
        (r"\(*\)", "∗"),
        (r"\ensuremath{\ast}", "∗"),
        ("*", "*"),
        ("**", "**"),
        (r"BI$_1$", "BI₁"),
        (r"BI\textsubscript{10}", "BI₁₀"),
        (r"$BI_{12}$", "BI₁₂"),
        (r"\textcolor{red}{\ensuremath{C}}", "C"),
        ("原6", "原6"),
    ] {
        assert_eq!(literal_tag(raw).as_deref(), Some(text), "{raw}");
    }
    for raw in [
        r"$\input{x}$",
        r"A$*$\input{x}",
        r"\ensuremath{\foo}",
        r"$a+b$",
        r#"$*$""$"#,
        r"$B_10$",
        r"$B_{x}$",
        r"BI$",
    ] {
        assert!(literal_tag(raw).is_none(), "{raw}");
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MathLink {
    Ref,
    Auto,
    EqRef,
    Plain,
    TextRef,
    TextPlain,
    Caption,
    PageCaption,
}

impl MathLink {
    fn prefix(self) -> &'static str {
        match self {
            Self::Ref => r#"\refnum(""#,
            Self::Auto => r#"\autoref(""#,
            Self::EqRef => r#"\eqnum(""#,
            Self::Plain => r#"\refnum_plain(""#,
            Self::TextRef => r#"\refnum(text=true, ""#,
            Self::TextPlain => r#"\refnum_plain(text=true, ""#,
            Self::Caption => r#"\mathlink(""#,
            Self::PageCaption => r#"\mathlink(page=true, ""#,
        }
    }
}

#[derive(Default)]
pub(super) struct Numbers {
    tags: BTreeMap<usize, Tag>,
    // Keep the display convention even when two references share a key.
    pub(super) links: BTreeMap<usize, MathLink>,
    pub(super) captions: BTreeMap<usize, String>,
    pub(super) caption_commands: std::collections::BTreeSet<(String, bool)>,
    // Some labels are introduced by a macro, so their family is known
    // only after the document pass has created the corresponding item.
    pub(super) infer_name: BTreeMap<usize, bool>,
}

impl Document {
    pub(super) fn math_caption(&mut self, key: &str, caption: &str, page: bool) -> String {
        let id = self.markers.len();
        let form = if page {
            MathLink::PageCaption
        } else {
            MathLink::Caption
        };
        let marker = self.math_number(key, form);
        if self.numbering.links.contains_key(&id) {
            self.numbering.captions.insert(id, caption.to_owned());
            marker
        } else {
            // An external document may supply a number but no local
            // destination. Keep the caption even when it has no link.
            self.notes.insert(format!("式内のリンク先: {key}"));
            caption.to_owned()
        }
    }

    pub(super) fn math_reference(&mut self, key: &str, parens: bool) -> String {
        self.math_number(
            key,
            if parens {
                MathLink::EqRef
            } else {
                MathLink::Ref
            },
        )
    }

    pub(super) fn math_number(&mut self, key: &str, form: MathLink) -> String {
        let expanded = self.expanded_key(key);
        let key = expanded.as_deref().unwrap_or(key).trim();
        if let Some(value) = self.external_number(key, false) {
            return if form == MathLink::EqRef {
                format!("({value})")
            } else {
                value
            };
        }
        let key = self
            .crossrefs
            .aliases
            .get(key)
            .map_or(key, String::as_str)
            .to_owned();
        if key.len() > 150
            || !key
                .chars()
                .all(|c| c.is_alphanumeric() || ":-._".contains(c))
        {
            self.notes
                .insert("数式内に複雑なラベル。参照先を確認".into());
            return key.to_owned();
        }
        self.numbering.links.insert(self.markers.len(), form);
        self.mark(key)
    }
}

pub(super) fn by_section(source: &str) -> bool {
    let source = strip_comments(source);
    source.contains(r"\numberwithin{equation}{section}")
        || source.contains(r"\counterwithin{equation}{section}")
}

impl Numbers {
    pub(super) fn reindex(&mut self, position: impl Fn(usize) -> usize) {
        self.tags = std::mem::take(&mut self.tags)
            .into_iter()
            .map(|(at, v)| (position(at), v))
            .collect();
    }

    pub(super) fn record(&mut self, at: usize, value: &str, parens: bool) {
        if let Some(value) = literal_tag(value) {
            self.tags.insert(at, Tag { value, parens });
        }
    }

    pub(super) fn resolve(
        &self,
        old: &str,
        map: &Value,
        preamble: &str,
        layout: &super::layout::Layout,
        changes: &mut Vec<Change>,
    ) -> BTreeMap<String, String> {
        let mut references = BTreeMap::new();
        let by_section = by_section(preamble);
        // The article and Japanese writers own live counters. Moving a
        // group label onto its last row would also change an aligned
        // equation into an align with the number below the middle.
        let ams = strip_comments(preamble)
            .split_once(r"\documentclass")
            .and_then(|(_, t)| group(super::skip_option(t)))
            .is_some_and(|(class, _)| class == "amsart");
        let numbered = !ams
            && layout.js.is_none()
            && !layout.document_equations
            && (layout.custom_head || !self.tags.is_empty())
            && !by_section;
        if !numbered && self.links.is_empty() && self.tags.is_empty() {
            return references;
        }
        let mut counter = 0;
        let mut section = 0;
        let mut theorem = 0;
        for item in map["items"].as_array().into_iter().flatten() {
            let raw = item["original"].as_str().unwrap_or_default();
            let original = raw.trim_start();
            let label = item["label"].as_str();
            match item["kind"].as_str() {
                Some("heading") if original.starts_with(r"\section{") => {
                    section += 1;
                    if by_section {
                        counter = 0;
                    }
                    if let Some(key) = label {
                        references.insert(key.into(), format!("§{section}"));
                    }
                }
                Some(
                    "lemma" | "theorem" | "proposition" | "definition" | "corollary" | "remark",
                ) => {
                    theorem += 1;
                    if let Some(key) = label {
                        references.insert(key.into(), format!("({theorem})"));
                    }
                }
                Some("equation" | "subequations") => {
                    let (Some(start), Some(end), Some(at)) = (
                        item["yu_start"].as_u64(),
                        item["yu_end"].as_u64(),
                        item["start"].as_u64(),
                    ) else {
                        continue;
                    };
                    let start = start as usize;
                    let Some(block) = old.get(start..end as usize).map(str::trim_end) else {
                        continue;
                    };
                    if !block.starts_with("$$")
                        || !block.ends_with("$$")
                        || block.contains(r"\literal(")
                    {
                        continue;
                    }
                    // The block includes indentation, but record() anchors
                    // the tag at the opening command, in UTF-8 bytes.
                    let opening = at as usize + (raw.len() - original.len());
                    let custom = self.tags.get(&opening);
                    let n = if let Some(tag) = custom {
                        tag.value.clone()
                    } else {
                        counter += 1;
                        if by_section && section > 0 {
                            format!("{section}.{counter}")
                        } else {
                            counter.to_string()
                        }
                    };
                    if let Some(key) = label {
                        references.insert(key.into(), format!("({n})"));
                    }
                    if item["kind"] == "subequations" || !numbered && custom.is_none() {
                        continue;
                    }
                    display_tag(old, start, block, custom, &n, changes);
                }
                _ => {}
            }
        }
        // A frame can own several equation labels. Match each successful
        // translation by its stable target, not by the order of raw labels.
        let anchors: BTreeMap<_, _> = map["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["kind"] == "frame")
            .flat_map(|item| item["equations"].as_array().into_iter().flatten())
            .filter_map(|eq| Some((eq["target"].as_str()?, eq["label"].as_str())))
            .collect();
        if map["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["kind"] == "frame"))
        {
            let mut n = 0usize;
            for f in map["math"]["formulas"].as_array().into_iter().flatten() {
                if f["kind"] != "equation" || !f["reason"].is_null() {
                    continue;
                }
                let (Some(at), Some(start), Some(end)) = (
                    f["start"].as_u64(),
                    f["yu_start"].as_u64(),
                    f["yu_end"].as_u64(),
                ) else {
                    continue;
                };
                let start = start as usize;
                let Some(block) = old.get(start..end as usize).filter(|s| s.ends_with("$$")) else {
                    continue;
                };
                // A numbered row with no \label has no map entry. Count
                // it and apply any custom tag just as on a named row.
                let key = match block.lines().next() {
                    Some("$$" | "$$:")
                        if block[..block.len() - 2].trim_end().ends_with(r" \numbered") =>
                    {
                        None
                    }
                    Some(header) => match header.strip_prefix("$$:").and_then(|id| anchors.get(id))
                    {
                        Some(key) => *key,
                        None => continue,
                    },
                    None => continue,
                };
                let value = if let Some(tag) = self.tags.get(&(at as usize)) {
                    display_tag(old, start, block, Some(tag), &tag.value, changes);
                    tag.value.clone()
                } else {
                    n += 1;
                    n.to_string()
                };
                if let Some(key) = key {
                    references.insert(key.to_owned(), format!("({value})"));
                }
            }
        }
        // A repeated TeX label is ambiguous. Never turn it into the
        // number of whichever display happened to be visited last.
        if !self.links.is_empty() {
            let labels = links::targets(map);
            references.retain(|key, _| matches!(labels.get(key.as_str()), Some(Some(_))));
        }
        references
    }
}

// The TeX reader sees placeholder atoms until the expansion pass. Only
// then can it distinguish the rows of an aligned box from a single row
// of a top-level align. A group owns one counter, even without a label.
pub(super) fn anonymous_groups(source: &str, map: &Value, changes: &mut Vec<Change>) {
    for f in map["math"]["formulas"].as_array().into_iter().flatten() {
        if f["kind"] != "equation" || f["reason"].is_string() {
            continue;
        }
        let (Some(a), Some(b)) = (f["yu_start"].as_u64(), f["yu_end"].as_u64()) else {
            continue;
        };
        let a = a as usize;
        let Some((open, rest)) = source.get(a..b as usize).and_then(|s| s.split_once('\n')) else {
            continue;
        };
        let Some(body) = rest
            .strip_suffix("$$")
            .and_then(|s| s.trim_end().strip_suffix(r" \numbered"))
        else {
            continue;
        };
        if open == "$$:" && body.trim_start().starts_with("multline(") && body.ends_with(')') {
            // multline is a whole display. Put the directive in the
            // last argument so it remains inside the group.
            let at = a + open.len() + 1 + body.len() - 1;
            changes.push(Change {
                start: at,
                end: at + r") \numbered".len(),
                insert: r" \numbered)".into(),
            });
        } else if open == "$$" && row_break(body) {
            changes.push(Change {
                start: a + 2,
                end: a + 2,
                insert: ":".into(),
            });
        }
    }
}

fn row_break(body: &str) -> bool {
    let mut quoted = false;
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' if quoted => {
                chars.next();
            }
            '\\' if chars.peek().is_some_and(|c| c.is_whitespace()) => return true,
            _ => {}
        }
    }
    false
}

fn display_tag(
    old: &str,
    start: usize,
    block: &str,
    custom: Option<&Tag>,
    n: &str,
    changes: &mut Vec<Change>,
) {
    let mut suffix = String::new();
    if let Some(header) = block.strip_prefix("$$:") {
        let Some((id, _)) = header.split_once('\n') else {
            return;
        };
        if !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return;
        }
        // The short $$:name form is a numbered group. A
        // custom tag instead needs a label on the final row.
        changes.push(Change {
            start: start + 2,
            end: start + 3 + id.len(),
            insert: String::new(),
        });
        if !id.is_empty() {
            suffix.push_str(&format!(r#" \label("{id}")"#));
        }
    }
    let stop = start + block.len() - 2;
    let pos = old[..stop].trim_end().len();
    // A manual tag replaces the anonymous counter from the TeX reader.
    // Do not leave a second directive or move a preceding macro's end.
    let at = old[start..pos]
        .strip_suffix(r" \numbered")
        .map_or(pos, |before| start + before.len());
    let name = if custom.is_some_and(|tag| !tag.parens) {
        "tag_plain"
    } else {
        "tag"
    };
    suffix.push_str(&format!(r#" \{name}("{n}")"#));
    changes.push(Change {
        start: at,
        end: pos,
        insert: suffix,
    });
}
