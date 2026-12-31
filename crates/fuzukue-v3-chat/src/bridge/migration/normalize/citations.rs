//! Keep citation keys and both optional notes separate. Only the formatter
//! assigns bibliography numbers, including after editing or reordering.
use super::*;

pub(super) struct Call<'a> {
    command: &'a str,
    keys: &'a str,
    before: Option<&'a str>,
    after: Option<&'a str>,
    field: Option<&'a str>,
}

pub(super) fn read<'a>(command: &'a str, text: &'a str) -> Option<(Call<'a>, &'a str)> {
    let field = match command {
        "cite" | "onlinecite" | "citep" | "autocite" | "parencite" | "footcite" | "supercite"
        | "smartcite" => None,
        "citeauthor" | "textcite" | "citet" => Some("author"),
        "citetitle" => Some("title"),
        "citeyear" | "citeyearpar" => Some("year"),
        "fullcite" | "footfullcite" => Some("full"),
        "citename" | "citelist" | "citefield" => Some(""),
        _ => return None,
    };
    let text = text.strip_prefix('*').unwrap_or(text);
    let (first, text) = option(text).map_or((None, text), |(arg, t)| (Some(arg), t));
    let (before, after, text) = match option(text) {
        Some((post, t)) => (first, Some(post), t),
        None => (None, first, text),
    };
    let (keys, mut tail) = group(text)?;
    let field = if field == Some("") {
        let (name, rest) = group(tail)?;
        if !matches!(
            name,
            "author"
                | "title"
                | "year"
                | "journal"
                | "booktitle"
                | "volume"
                | "number"
                | "pages"
                | "publisher"
                | "doi"
                | "url"
                | "edition"
                | "note"
        ) {
            return None;
        }
        tail = rest;
        Some(name)
    } else {
        field
    };
    Some((
        Call {
            command,
            keys,
            before: before.filter(|v| !v.trim().is_empty()),
            after: after.filter(|v| !v.trim().is_empty()),
            field,
        },
        tail,
    ))
}

impl Document {
    pub(super) fn bibliography_style<'a>(&mut self, cmd: &str, text: &'a str) -> Option<&'a str> {
        if cmd != "bibliographystyle" {
            return None;
        }
        let (name, tail) = group(text)?;
        let name = name.trim();
        // A project may name its style relative to the TeX root.
        // Select the built-in formatter without opening or running a BST.
        let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let stem = file.strip_suffix(".bst").unwrap_or(file);
        self.bib_style = ["abbrv", "plain", "jplain", "amsplain", "unsrt", "tjm"]
            .into_iter()
            .find(|style| *style == stem);
        if self.bib_style.is_none() {
            self.notes.insert(format!("文献スタイルを確認: {name}"));
        }
        Some(tail)
    }

    pub(super) fn citation(&mut self, call: Call<'_>, depth: usize) -> Result<()> {
        let Call {
            command,
            keys,
            before,
            after,
            field,
        } = call;
        if before.is_none() && after.is_none() && self.manual_author(command, keys) {
            return Ok(());
        }
        if before.is_none()
            && self.author_year_style().is_some()
            && matches!(
                command,
                "citep" | "parencite" | "cite" | "citet" | "textcite"
            )
            && self.manual_group(keys, after, depth, matches!(command, "citep" | "parencite"))?
        {
            return Ok(());
        }
        let english = self.layout.js.as_ref().is_none_or(|js| js.english);
        let foot = matches!(command, "footcite" | "footfullcite");
        if foot {
            self.notes
                .insert("脚注の引用は文献リンクを保って本文中に配置".into());
        }
        let wrapped = foot || matches!(command, "citeyearpar");
        if wrapped {
            self.text.push(if english { '(' } else { '（' });
        }
        if let Some(pre) = before {
            self.render(pre.trim(), depth + 1)?;
            self.text.push(' ');
        }
        // A .bib file supplies named fields, unlike a list of formatted
        // \bibitem entries. Keep a numeric link for textual citations too.
        if let Some(field) = field.filter(|_| !self.bib_keys.is_empty()) {
            let textual = matches!(command, "citet" | "textcite");
            for (i, k) in keys.split(',').map(str::trim).enumerate() {
                if i > 0 {
                    self.text.push_str(if english { ", " } else { "、" });
                }
                let Some(Some(exact)) = self.bib_keys.get(&k.to_ascii_lowercase()) else {
                    self.unresolved(&format!("\\{command}{{{k}}}"));
                    continue;
                };
                let exact = exact.clone();
                self.bib_fields.insert(exact.clone());
                self.emit(format!(r#"\bib_field(references, "{exact}", "{field}")"#));
                if textual {
                    self.text.push(' ');
                    self.citation_number(&exact, None, depth)?;
                }
            }
            if let Some(post) = after {
                self.text.push_str(if english { ", " } else { "、" });
                self.render(post, depth + 1)?;
            }
        } else {
            if field.is_some() {
                self.notes.insert(
                    "著者・書名などの構造化された文献データがないため引用番号で表示".into(),
                );
            }
            self.citation_number(keys, after, depth)?;
        }
        if wrapped {
            self.text.push(if english { ')' } else { '）' });
        }
        Ok(())
    }

    fn citation_number(&mut self, key: &str, locator: Option<&str>, depth: usize) -> Result<()> {
        if (self.manual.active() || self.external.bibliography.active())
            && self.manual_cite(key, locator, depth)?
        {
            return Ok(());
        }
        if !self.bib_keys.is_empty()
            && key.split(',').any(|name| {
                !self
                    .bib_keys
                    .contains_key(&name.trim().to_ascii_lowercase())
            })
        {
            let mut first = true;
            for name in key.split(',').map(str::trim) {
                if !first {
                    self.text.push('、');
                }
                first = false;
                if let Some(exact) = self.bib_keys.get(&name.to_ascii_lowercase()) {
                    self.text
                        .push_str(&format!("\\cite{{{}}}", exact.as_deref().unwrap_or(name)));
                } else {
                    self.unresolved(&format!("\\cite{{{name}}}"));
                    self.notes
                        .insert(format!("文献データベースに見つからない引用キー: {name}"));
                }
            }
            if let Some(loc) = locator {
                self.text.push('（');
                self.render(loc, depth + 1)?;
                self.text.push('）');
            }
            return Ok(());
        }
        self.text.push_str(r"\cite");
        // A locator with its own cross-references must be
        // rendered with the surrounding document's catalog.
        let rich = locator.filter(|loc| {
            [r"\Cref", r"\cref", r"\eqref", r"\ref", r"\pageref"]
                .iter()
                .any(|cmd| loc.contains(cmd))
        });
        if let Some(loc) = locator.filter(|_| rich.is_none()) {
            let note = citation_locator(loc, !key.contains(','));
            self.text.push_str(&format!("[{note}]"));
        }
        let keys = key
            .split(',')
            .map(|k| {
                if let Some(Some(exact)) = self.bib_keys.get(&k.trim().to_ascii_lowercase()) {
                    if k.trim() != exact {
                        self.notes
                            .insert(format!("文献キーを照合: {} → {exact}", k.trim()));
                        return exact.as_str();
                    }
                }
                k
            })
            .collect::<Vec<_>>()
            .join(",");
        self.text.push_str(&format!("{{{keys}}}"));
        if let Some(loc) = rich {
            let english = self.layout.js.as_ref().is_none_or(|js| js.english);
            self.text.push_str(if english { " (" } else { "（" });
            self.render(loc, depth + 1)?;
            self.text.push(if english { ')' } else { '）' });
        }
        Ok(())
    }
}
