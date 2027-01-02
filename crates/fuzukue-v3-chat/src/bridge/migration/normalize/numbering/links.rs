//! Expand only complete text atoms in successfully translated formulas.
//! One atom may contain both prose and several independent references.
//! Leave opaque strings and literal fallback formulas to the ordinary
//! marker pass. Their contents are not executable Yumark.
use super::{BTreeMap, Change, Document, MathLink, Numbers, Value};
use std::collections::BTreeSet;

pub(in crate::bridge::migration) fn targets(map: &Value) -> BTreeMap<&str, Option<(&str, &str)>> {
    let mut out = BTreeMap::new();
    for item in map["items"].as_array().into_iter().flatten() {
        let kind = item["kind"].as_str().unwrap_or_default();
        let numbered = matches!(
            kind,
            "heading"
                | "equation"
                | "subequations"
                | "example"
                | "exercise"
                | "lemma"
                | "theorem"
                | "proposition"
                | "definition"
                | "corollary"
                | "remark"
                | "figure"
                | "table"
        );
        for entry in std::iter::once(item)
            .filter(|_| numbered)
            .chain(item["equations"].as_array().into_iter().flatten())
        {
            let Some(label) = entry["label"].as_str() else {
                continue;
            };
            // A repeated source label is ambiguous even if its escaped
            // Yumark handle has a disambiguating suffix.
            let target = entry["target"].as_str().filter(|s| {
                !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            });
            let family = match kind {
                "frame" | "subequations" => "equation",
                "heading" => "section",
                _ => kind,
            };
            out.entry(label)
                .and_modify(|v| *v = None)
                .or_insert(target.map(|t| (t, family)));
        }
    }
    out
}

impl Document {
    // Both the import and the independent reread of the original manuscript
    // must produce exactly the same manifest. Use the final formula ranges,
    // including any rebasing from indentation, and never trust stored notes.
    pub(in crate::bridge::migration) fn note_math_links(&mut self, source: &str, map: &Value) {
        if self.numbering.links.is_empty() {
            return;
        }
        let labels = targets(map);
        let mut active = BTreeMap::new();
        for formula in map["math"]["formulas"].as_array().into_iter().flatten() {
            let (Some(start), Some(end)) =
                (formula["yu_start"].as_u64(), formula["yu_end"].as_u64())
            else {
                continue;
            };
            let Some(math) = source.get(start as usize..end as usize) else {
                continue;
            };
            for form in [
                MathLink::Ref,
                MathLink::Auto,
                MathLink::EqRef,
                MathLink::Plain,
                MathLink::TextRef,
                MathLink::TextPlain,
                MathLink::Caption,
                MathLink::PageCaption,
            ] {
                for tail in math.split(form.prefix()).skip(1) {
                    if let Some((name, _)) = tail.split_once('"') {
                        *active.entry((name, form.prefix())).or_insert(0usize) += 1;
                    }
                }
            }
        }
        for (&id, form) in &self.numbering.links {
            let key = &self.markers[id];
            let Some(Some((name, _))) = labels.get(key.as_str()) else {
                self.notes.insert(format!("数式内の参照先を確認: {key}"));
                continue;
            };
            if let Some(n) = active.get_mut(&(*name, form.prefix())).filter(|n| **n > 0) {
                *n -= 1;
            } else {
                self.notes.insert(format!(
                    "数式内の参照は自動更新されないため編集後に番号を照合: {key}"
                ));
            }
        }
    }
}

impl Numbers {
    pub(in super::super) fn math_links(
        &self,
        source: &str,
        map: &Value,
        doc: &Document,
        changes: &mut Vec<Change>,
    ) -> BTreeSet<usize> {
        let mut handled = BTreeSet::new();
        if self.links.is_empty() {
            return handled;
        }
        let targets = targets(map);
        for formula in map["math"]["formulas"].as_array().into_iter().flatten() {
            if formula["reason"].is_string() {
                continue;
            }
            let (Some(start), Some(end)) =
                (formula["yu_start"].as_u64(), formula["yu_end"].as_u64())
            else {
                continue;
            };
            let start = start as usize;
            let Some(math) = source
                .get(start..end as usize)
                .filter(|s| s.contains('\u{e000}'))
            else {
                continue;
            };
            let mut quotes = math.match_indices('"').map(|(i, _)| i);
            while let (Some(a), Some(b)) = (quotes.next(), quotes.next()) {
                let before = &math[..a];
                let after = &math[b + 1..];
                // op, tag and user functions taking string arguments
                // cannot receive a sequence of math nodes.
                if [
                    "op(",
                    "limits(",
                    r"\tag(",
                    r"\tag_plain(",
                    r"\label(",
                    r"\intertext(",
                    r"\literal(",
                ]
                .iter()
                .any(|k| before.ends_with(k))
                {
                    continue;
                }
                let Some((mut insert, offsets)) = self.atom(&math[a + 1..b], &targets, doc) else {
                    continue;
                };
                if before.ends_with(['^', '_']) && insert.contains(' ') {
                    insert = format!("({insert})");
                }
                // Word boundaries were implicit on either side of a quote.
                if (before.ends_with(char::is_alphanumeric)
                    && (insert.starts_with('\\') || insert.starts_with("normal(")))
                    || (before.ends_with('"')
                        && !changes
                            .last()
                            .is_some_and(|c| c.end == start + a && c.insert.ends_with(' ')))
                {
                    insert.insert(0, ' ');
                }
                if (after.starts_with(char::is_alphanumeric) && insert.ends_with(')'))
                    || after.starts_with('"')
                {
                    insert.push(' ');
                }
                if handled.contains(&(start + a + 1 + offsets[0])) {
                    continue;
                }
                handled.extend(offsets.into_iter().map(|at| start + a + 1 + at));
                changes.push(Change {
                    start: start + a,
                    end: start + b + 1,
                    insert,
                });
            }
        }
        handled
    }

    fn atom(
        &self,
        mut s: &str,
        targets: &BTreeMap<&str, Option<(&str, &str)>>,
        doc: &Document,
    ) -> Option<(String, Vec<usize>)> {
        let size = s.len();
        let mut parts = Vec::new();
        let mut offsets = Vec::new();
        while let Some((plain, rest)) = s.split_once('\u{e000}') {
            let (id, tail) = rest.split_once('\u{e001}')?;
            let id = id.parse::<usize>().ok()?;
            let prefix = self.links.get(&id)?.prefix();
            let (target, family) = targets
                .get(doc.markers.get(id)?.as_str())
                .copied()
                .flatten()?;
            let mut label = plain.to_owned();
            if let Some(&cap) = self.infer_name.get(&id) {
                let name = doc
                    .crossrefs
                    .name(family, cap, false)
                    .filter(|s| s.chars().all(|c| c.is_alphanumeric() || c == ' '))?;
                label.push_str(name);
                if name.is_ascii() {
                    label.push(' ');
                }
            }
            // The space between the cleveref name and number is real glue,
            // even in math mode. Preserve the ordinary quoted fallback for
            // names that cannot be written as a literal math alphabet.
            if let Some(name) = label.strip_suffix(' ').filter(|name| {
                doc.crossrefs.math_names.contains(&id)
                    && !name.is_empty()
                    && name.bytes().all(|c| c.is_ascii_alphabetic())
            }) {
                parts.push(format!(r#"normal({name}) " ""#));
            } else if !label.is_empty() {
                parts.push(format!(r#""{label}""#));
            }
            offsets.push(size - s.len() + plain.len());
            if let Some(caption) = self.captions.get(&id) {
                parts.push(format!(r#"{prefix}{target}", "{caption}")"#));
            } else {
                parts.push(format!(r#"{prefix}{target}")"#));
            }
            s = tail;
        }
        if offsets.is_empty() {
            return None;
        }
        if !s.is_empty() {
            parts.push(format!(r#""{s}""#));
        }
        Some((parts.join(" "), offsets))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn convert(doc: &Document, math: &str, items: Value) -> (String, usize) {
        let source = format!("本文 $ {math} $");
        let lo = source.find(math).unwrap();
        let map = json!({"items":items, "math":{"formulas":[
            {"yu_start":lo, "yu_end":lo + math.len()}
        ]}});
        let mut edits = vec![];
        let offsets = doc.numbering.math_links(&source, &map, doc, &mut edits);
        assert!(offsets.iter().all(|i| source[*i..].starts_with('\u{e000}')));
        let mut result = math.to_owned();
        for e in edits.into_iter().rev() {
            result.replace_range(e.start - lo..e.end - lo, &e.insert);
        }
        (result, offsets.len())
    }

    #[test]
    fn one_target_can_be_printed_both_with_and_without_parentheses() {
        let mut doc = Document::default();
        doc.crossrefs.aliases.insert("other".into(), "eq:x".into());
        let raw = doc.math_reference("other", false);
        let eq = doc.math_reference("eq:x", true);
        let items = json!([{"kind":"equation","label":"eq:x","target":"eq_x"}]);
        let (out, count) = convert(&doc, &format!(r#"a"{raw}と{eq}"b"#), items.clone());
        assert_eq!(out, r#"a \refnum("eq_x") "と" \eqnum("eq_x") b"#);
        assert_eq!(count, 2);
        let (out, count) = convert(&doc, &format!(r#""{raw}""{eq}""#), items.clone());
        assert_eq!(out, r#"\refnum("eq_x") \eqnum("eq_x")"#);
        assert_eq!(count, 2);
        let (out, count) = convert(&doc, &format!(r#"x^"{eq}式"" ""{raw}"" ""#), items);
        assert_eq!(out, r#"x^(\eqnum("eq_x") "式") " " \refnum("eq_x") " ""#);
        assert_eq!(count, 2);
    }

    #[test]
    fn math_cleveref_uses_the_shared_counter_and_keeps_the_number_live() {
        let mut doc = Document::default();
        doc.statements
            .declare("theorem", "Theorem", None, None, false);
        doc.statements
            .declare("lemma", "Lemma", Some("theorem"), None, false);
        doc.crossrefs.english_names();
        doc.crossrefs.collect(
            r"\begin{lemma}\label{x}Text\end{lemma}",
            Some(&doc.statements),
        );
        let item = json!({"kind":"lemma","label":"x","target":"lem_x"});
        let upper = doc.math_link("Cref", "x");
        let lower = doc.math_link("cref", "x");
        let text = doc.math_text_link("Cref", "x");
        let input = format!(r#"a"{upper}"b+"{lower}"+"{text}""#);
        let (out, count) = convert(&doc, &input, json!([item]));
        assert_eq!(count, 3);
        assert_eq!(
            out,
            r#"a normal(Theorem) " " \refnum("lem_x") b+normal(theorem) " " \refnum("lem_x")+"Theorem " \refnum("lem_x")"#
        );
        for items in [json!([]), json!([item, item])] {
            assert_eq!(convert(&doc, &input, items), (input.clone(), 0));
        }
    }

    #[test]
    fn math_cleveref_does_not_restyle_groups_or_multiword_names() {
        let mut doc = Document::default();
        doc.crossrefs.english_names();
        doc.crossrefs.collect(r"\section{Title}\label{a}", None);
        let item = json!({"kind":"heading","label":"a","target":"sec_a"});
        let group = doc.math_link("Cref", "a,a");
        let (out, count) = convert(&doc, &format!(r#""{group}""#), json!([item]));
        assert_eq!(count, 2);
        assert!(!out.contains("normal("));
        doc.crossrefs
            .declaration("Crefname", "{section}{Main section}{Main sections}")
            .unwrap();
        let custom = doc.math_link("Cref", "a");
        let (out, count) = convert(&doc, &format!(r#""{custom}""#), json!([item]));
        assert_eq!(count, 1);
        assert_eq!(out, r#""Main section " \refnum("sec_a")"#);
    }

    #[test]
    fn math_autoref_follows_the_target_instead_of_copying_its_title() {
        let mut doc = Document::default();
        let item = json!({"kind":"lemma","label":"lem:x","target":"lem_x"});
        let named = doc.math_text_link("autoref", "lem:x");
        let plain = doc.math_text_link("ref", "lem:x");
        let input = format!(r#""{named}と{plain}""#);
        let (out, count) = convert(&doc, &input, json!([item]));
        assert_eq!(count, 2);
        assert_eq!(out, r#"\autoref("lem_x") "と" \refnum("lem_x")"#);
        assert_eq!(convert(&doc, &input, json!([item, item])), (input, 0));
    }

    #[test]
    fn a_caption_is_independent_of_the_destination_number() {
        let mut doc = Document::default();
        let left = doc.math_caption("eq:x", "比較", true);
        let right = doc.math_caption("eq:x", "see this", false);
        let items = json!([{"kind":"equation","label":"eq:x","target":"eq_x"}]);
        let (out, count) = convert(&doc, &format!(r#""{left}と{right}""#), items);
        assert_eq!(count, 2);
        assert_eq!(
            out,
            r#"\mathlink(page=true, "eq_x", "比較") "と" \mathlink("eq_x", "see this")"#
        );
    }

    #[test]
    fn ambiguity_and_unresolved_keys_keep_the_entire_atom_on_the_literal_path() {
        let mut doc = Document::default();
        let tag = doc.math_reference("a", true);
        let same = json!({"kind":"equation","label":"a","target":"a"});
        for items in [
            json!([]),
            json!([same, same]),
            json!([{"kind":"equation","label":"a","target":"a()"}]),
        ] {
            let input = format!(r#""{tag}""#);
            assert_eq!(convert(&doc, &input, items), (input, 0));
        }
        let missing = doc.math_reference("b", true);
        for input in [
            format!(r#""{tag}と{missing}""#),
            format!(r#"\tag("{tag}")"#),
            format!(r#"op("{tag}")"#),
        ] {
            assert_eq!(convert(&doc, &input, json!([same])), (input, 0));
        }
    }
}
