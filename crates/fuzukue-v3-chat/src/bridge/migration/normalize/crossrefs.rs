//! Keep the reference itself live when cleveref supplies a prefix. Resolve
//! kind from the labelled object (including forward references and shared
//! counters), never by guessing from a label's spelling.
use super::*;

#[derive(Default)]
pub(super) struct CrossRefs {
    names: BTreeMap<String, (String, String)>,
    capital: BTreeMap<String, (String, String)>,
    labels: BTreeMap<String, String>,
    pub(super) aliases: BTreeMap<String, String>,
    urls: BTreeSet<String>,
}

// amsmath saves the original \label as \ltx@label. A document may
// attach additional reference keys to one display using this literal name.
// Never expand the contents of an arbitrary \csname.
fn adjacent_label(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    s.strip_prefix(r"\label")
        .or_else(|| s.strip_prefix(r"\csname ltx@label\endcsname"))
        .and_then(group)
}

impl CrossRefs {
    pub(super) fn after_aliases<'s>(&self, key: &str, mut tail: &'s str) -> &'s str {
        while let Some((other, rest)) = adjacent_label(tail) {
            if self.aliases.get(other.trim()).map(String::as_str) != Some(key.trim()) {
                break;
            }
            tail = rest;
        }
        tail
    }

    pub(super) fn add_external(&mut self, external: &Catalog) {
        for (key, name) in external.entries() {
            self.labels
                .entry(key.to_owned())
                .or_insert_with(|| name.to_owned());
        }
    }
    pub(super) fn declaration<'s>(&mut self, cmd: &str, t: &'s str) -> Option<&'s str> {
        if cmd == "DeclareUrlCommand" {
            let (name, t) = arg(t)?;
            let (_, after) = group(t)?;
            self.urls.insert(name.strip_prefix('\\')?.into());
            return Some(after);
        }
        if !matches!(cmd, "crefname" | "Crefname") {
            return None;
        }
        let (kind, t) = group(t)?;
        let (one, t) = group(t)?;
        let (many, after) = group(t)?;
        let names = if cmd == "Crefname" {
            &mut self.capital
        } else {
            &mut self.names
        };
        names.insert(
            kind.to_owned(),
            (jsclasses::literal(one)?, jsclasses::literal(many)?),
        );
        Some(after)
    }

    pub(super) fn url(&self, cmd: &str) -> bool {
        cmd == "nolinkurl" || self.urls.contains(cmd)
    }

    pub(super) fn collect(&mut self, mut body: &str) {
        let mut current = "";
        let mut stack = vec![];
        while !body.is_empty() {
            if let Some(t) = opaque(body) {
                body = t;
                continue;
            }
            let Some((cmd, t)) = command(body) else {
                body = &body[body.chars().next().unwrap().len_utf8()..];
                continue;
            };
            body = t;
            match cmd {
                "begin" => {
                    let Some((kind, t)) = group(t) else {
                        continue;
                    };
                    stack.push(current);
                    current =
                        match kind.trim_end_matches('*') {
                            "equation" | "align" | "alignat" | "gather" | "eqnarray"
                            | "multline" => "equation",
                            "aligned" | "alignedat" | "gathered" | "split" | "center"
                            | "minipage" => current,
                            name => name,
                        };
                    body = t;
                }
                "[" => {
                    stack.push(current);
                    current = "equation";
                }
                "end" => {
                    current = stack.pop().unwrap_or("");
                    if let Some((_, t)) = group(t) {
                        body = t;
                    }
                }
                "]" => current = stack.pop().unwrap_or(""),
                "part" | "chapter" | "section" | "subsection" | "subsubsection" | "paragraph" => {
                    current = cmd
                }
                "label" => {
                    if let Some((key, t)) = group(skip_option(t)) {
                        if !current.is_empty() && current.len() <= 80 {
                            self.labels.insert(key.trim().to_owned(), current.into());
                        }
                        body = t;
                        while let Some((other, after)) = adjacent_label(body) {
                            if !key.is_empty()
                                && !other.is_empty()
                                && other.trim() != key.trim()
                                && !key.contains('\\')
                                && !other.contains('\\')
                            {
                                self.labels.insert(other.trim().into(), current.into());
                                self.aliases.insert(other.trim().into(), key.trim().into());
                            }
                            body = after;
                        }
                    }
                }
                _ => (),
            }
        }
    }

    fn name(&self, what: &str, cap: bool, many: bool) -> Option<&str> {
        let pair = self
            .capital
            .get(what)
            .filter(|_| cap)
            .or_else(|| self.names.get(what));
        if let Some(pair) = pair {
            return Some(if many { &pair.1 } else { &pair.0 });
        }
        Some(match what {
            "chapter" => "章",
            "section" | "subsection" | "subsubsection" => "節",
            "equation" => "式",
            "figure" => "図",
            "table" => "表",
            "theorem" | "thm" => "定理",
            "lemma" | "lem" => "補題",
            "definition" | "defn" => "定義",
            "proposition" | "prop" => "命題",
            "corollary" | "cor" => "系",
            "remark" | "rem" => "注意",
            "example" => "例",
            "exercise" => "演習問題",
            _ => return None,
        })
    }
}

impl Document {
    pub(super) fn clever<'s>(&mut self, cmd: &str, t: &'s str) -> Option<&'s str> {
        if !matches!(
            cmd,
            "cref" | "Cref" | "crefrange" | "Crefrange" | "namecref" | "nameCref" | "labelcref"
        ) {
            return None;
        }
        let (list, mut tail) = group(t.trim_start_matches('*'))?;
        let mut keys: Vec<_> = list.split(',').map(str::trim).collect();
        let range = cmd.ends_with("range");
        if range {
            let (last, t) = group(tail)?;
            keys.push(last.trim());
            tail = t;
        }
        if keys.len() > 256
            || keys
                .iter()
                .any(|k| k.is_empty() || k.contains(['\\', '{', '}', '%']))
        {
            return None;
        }
        let mut i = 0;
        while i < keys.len() {
            let kind = self
                .crossrefs
                .labels
                .get(keys[i])
                .cloned()
                .unwrap_or_default();
            let mut end = i + 1;
            while end < keys.len() && self.crossrefs.labels.get(keys[end]) == Some(&kind) {
                end += 1;
            }
            if i > 0 {
                self.text.push('、');
            }
            if cmd != "labelcref" {
                if let Some(name) = self
                    .crossrefs
                    .name(&kind, cmd.contains('C'), end > i + 1)
                    .or_else(|| self.theorems.get(&kind).map(String::as_str))
                {
                    if name.chars().all(|c| c.is_alphanumeric() || c == '\u{a0}') {
                        self.text.push_str(name);
                        if name.is_ascii() {
                            self.text.push(' ');
                        }
                    } else {
                        self.emit(format!("\\tex_char(\"{}\")", verbatim::quoted(name, false)));
                    }
                } else if cmd.starts_with("name") {
                    self.notes.insert(format!("参照名を確認: {}", keys[i]));
                }
            }
            if !cmd.starts_with("name") {
                for (at, key) in keys[i..end].iter().enumerate() {
                    if at > 0 {
                        self.text.push(if range { '–' } else { '、' });
                    }
                    if self.external_ref(key, kind == "equation", false) {
                        continue;
                    }
                    if self.layout.js.is_some() {
                        self.emit(if kind == "equation" {
                            r"\tex_paren"
                        } else {
                            r"\tex_number"
                        });
                    }
                    self.reference(key, false);
                }
            }
            i = end;
        }
        Some(tail)
    }
}
