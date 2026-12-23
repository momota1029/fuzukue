//! Keep the author's order, display labels and citation links for a
//! local thebibliography. A manual entry is a normal editable paragraph.
use super::{command, group, opaque, option, skip_option, BTreeMap, Document, Result};

#[derive(Default, Clone)]
pub(super) struct Items(BTreeMap<String, (usize, String)>);

impl Items {
    pub(super) fn read(body: &str) -> Self {
        let mut items = BTreeMap::new();
        let mut active = false;
        let mut s = body;
        while !s.is_empty() {
            if let Some(t) = opaque(s) {
                s = t;
                continue;
            }
            if let Some((cmd, t)) = command(s) {
                s = t;
                if matches!(cmd, "begin" | "end")
                    && group(t).is_some_and(|p| p.0 == "thebibliography")
                {
                    active = cmd == "begin";
                }
                if active && cmd == "bibitem" {
                    let Some((key, rest)) = group(skip_option(t)) else {
                        return Self::default();
                    };
                    if key.is_empty() || key.len() > 150 || items.contains_key(key) {
                        return Self::default();
                    }
                    let i = items.len() + 1;
                    let value = option(t).map_or_else(|| i.to_string(), |p| p.0.to_owned());
                    if value.len() > 100
                        || value.is_empty()
                        || !value
                            .chars()
                            .all(|c| c.is_alphanumeric() || " .-,:+;()–—".contains(c))
                    {
                        return Self::default();
                    }
                    items.insert(key.to_owned(), (i, value));
                    s = rest;
                }
            } else {
                s = &s[s.chars().next().unwrap().len_utf8()..];
            }
        }
        Self(items)
    }

    pub(super) fn active(&self) -> bool {
        !self.0.is_empty()
    }
}

// Keep common citation keys recognizable and disjoint from generated
// identifiers. All keys ultimately travel as string data.
fn reference(key: &str, n: usize) -> String {
    if !key.starts_with("entry-")
        && key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-:._".contains(&c))
    {
        key.into()
    } else {
        format!("entry-{n}")
    }
}

impl Document {
    pub(super) fn manual_work(&mut self, key: &str) -> bool {
        if let Some((i, name)) = self.manual.0.get(key) {
            let key = reference(key, *i);
            self.emit(format!(r#"\bibitem("{key}", "{name}")"#));
            true
        } else {
            false
        }
    }

    pub(super) fn manual_cite(
        &mut self,
        keys: &str,
        loc: Option<&str>,
        depth: usize,
    ) -> Result<bool> {
        if !self.manual.active() && self.external.bibliography.active() {
            let Some(values) = keys
                .split(',')
                .map(|key| {
                    self.external
                        .bibliography
                        .0
                        .get(key.trim())
                        .map(|(_, label)| label.as_str())
                })
                .collect::<Option<Vec<_>>>()
            else {
                return Ok(false);
            };
            let values = values.join(", ");
            let key = super::verbatim::quoted(keys, false);
            self.notes
                .insert("分割原稿の文献番号は親原稿の文献一覧に基づく固定値".into());
            if let Some(page) = loc.filter(|s| !s.is_empty()) {
                self.emit(format!(r#"\external_ref("{key}","[{values}, ")"#));
                self.render(page, depth + 1)?;
                self.emit(r#"\chars("]")"#);
            } else {
                self.emit(format!(r#"\external_ref("{key}","[{values}]")"#));
            }
            return Ok(true);
        }
        let Some(ids) = keys
            .split(',')
            .map(|k| {
                self.manual
                    .0
                    .get(k.trim())
                    .map(|v| reference(k.trim(), v.0))
            })
            .collect::<Option<Vec<_>>>()
        else {
            return Ok(false);
        };
        if let [key] = ids.as_slice() {
            if loc.is_none_or(str::is_empty) {
                self.emit(format!(r#"\citation("{key}")"#));
                return Ok(true);
            }
        }
        self.emit(r"\citations[");
        for (j, i) in ids.iter().enumerate() {
            if j > 0 {
                self.text.push_str(", ");
            }
            self.emit(format!(r#"\bibref("{i}")"#));
        }
        if let Some(page) = loc.filter(|s| !s.is_empty()) {
            self.text.push_str(", ");
            self.render(page, depth + 1)?;
        }
        self.emit("]");
        Ok(true)
    }
}
