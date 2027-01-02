//! Recover literal cross-document numbers from sources in the project.
//! Keep external labels separate. Never use an auxiliary file as input,
//! follow its links, or infer a number from the spelling of a key.
use super::{
    command, declaration, group, opaque, option, skip_option, BTreeMap, BTreeSet, Document,
};

mod history;

const PENDING_LABEL: &str = "外部参照: ";

#[derive(Clone, Default)]
pub(in super::super) struct Catalog {
    pub(in super::super) pages: BTreeMap<String, String>,
    labels: BTreeMap<String, Option<(String, String)>>,
    prefixes: BTreeSet<String>,
    history: history::Hints,
    pub(super) bibliography: super::manual::Items,
}

fn valid_key(k: &str) -> bool {
    k.len() <= 180
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":._-+".contains(&b))
}

#[derive(Default)]
struct Counters<'a> {
    alias: BTreeMap<&'a str, &'a str>,
    parent: BTreeMap<&'a str, &'a str>,
    count: BTreeMap<&'a str, i32>,
    unsupported: BTreeSet<&'a str>,
    prefix: BTreeMap<&'a str, &'a str>,
    letters: BTreeSet<&'a str>,
    appendix: bool,
    book: bool,
}
impl<'a> Counters<'a> {
    fn number(&self, mut counter: &'a str) -> Option<String> {
        let mut parts = Vec::new();
        loop {
            if parts.len() > 5 || self.unsupported.contains(counter) {
                return None;
            }
            let n = self.count.get(counter).copied().unwrap_or(0);
            let v = if self.letters.contains(counter)
                || self.appendix && counter == if self.book { "chapter" } else { "section" }
            {
                if !(1..=26).contains(&n) {
                    return None;
                }
                char::from(b'A' + n as u8 - 1).to_string()
            } else {
                n.to_string()
            };
            if let Some(prefix) = self.prefix.get(counter) {
                parts.push(format!("{prefix}{v}"));
                break;
            }
            parts.push(v);
            let Some(&up) = self.parent.get(counter) else {
                break;
            };
            counter = up;
        }
        parts.reverse();
        Some(parts.join("."))
    }
    fn step(&mut self, name: &'a str) -> Option<(&'a str, String)> {
        let counter = self.alias.get(name).copied().unwrap_or(name);
        let n = self.count.entry(counter).or_default();
        *n = n.checked_add(1)?;
        for (&key, &up) in &self.parent {
            if up == counter || self.parent.get(up) == Some(&counter) {
                self.count.insert(key, 0);
            }
        }
        Some((name, self.number(counter)?))
    }
}

impl Catalog {
    // Standalone TeX may carry the external label in its own preamble.
    // Only accept literal numbers and the three empty hyperlink fields.
    // Neither an embedded command nor an auxiliary file is consulted.
    pub(super) fn standalone<'a>(&mut self, tail: &'a str) -> Option<&'a str> {
        let (key, tail) = group(tail)?;
        let (fields, after) = group(tail)?;
        let (number, tail) = group(fields)?;
        let (page, rest) = group(tail)?;
        let valid = |v: &str| {
            v == "??"
                || (!v.is_empty()
                    && v.len() <= 180
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".:-+".contains(&b)))
        };
        if rest != "{}{}{}"
            || !valid_key(key)
            || key.is_empty()
            || !valid(number)
            || !valid(page)
            || self.labels.len() >= 40000
        {
            return None;
        }
        if self.labels.contains_key(key) {
            self.labels.insert(key.into(), None);
            self.pages.remove(key);
        } else {
            self.record(
                "",
                key,
                (number != "??").then(|| ("external", number.to_owned())),
            );
            if page != "??" {
                self.pages.insert(key.into(), page.to_owned());
            }
        }
        Some(after)
    }

    fn record(&mut self, prefix: &str, key: &str, target: Option<(&str, String)>) {
        if valid_key(key) && !key.is_empty() && self.labels.len() < 40000 {
            self.labels
                .entry(format!("{prefix}{key}"))
                .and_modify(|p| *p = None)
                .or_insert_with(|| target.map(|(kind, value)| (kind.to_owned(), value)));
        }
    }

    // A latexdiff preamble sometimes freezes references to removed
    // sections. Read only literal numeric records with a matching
    // cleveref kind. No macro expansion or auxiliary file lookup.
    pub(super) fn frozen_references(&mut self, preamble: &str) -> usize {
        let mut kinds = BTreeMap::new();
        let mut values = Vec::new();
        for line in preamble.lines() {
            let Some((key, fields)) = line
                .trim()
                .strip_prefix(r"\expandafter\gdef\csname r@")
                .and_then(|s| s.split_once(r"\endcsname"))
            else {
                continue;
            };
            let Some((record, "")) = group(fields) else {
                continue;
            };
            let Some((value, t)) = group(record) else {
                continue;
            };
            if let Some(key) = key.strip_suffix("@cref") {
                if let Some((kind, _)) = option(value) {
                    if matches!(
                        kind,
                        "section"
                            | "subsection"
                            | "subsubsection"
                            | "chapter"
                            | "equation"
                            | "theorem"
                            | "lemma"
                            | "figure"
                            | "table"
                    ) {
                        kinds.insert(key, kind);
                    }
                }
            } else if let Some((page, _)) = group(t) {
                let valid = |s: &str| {
                    !s.is_empty()
                        && s.len() <= 32
                        && s.split('.').all(|p| {
                            !p.is_empty()
                                && p.bytes()
                                    .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
                        })
                };
                if valid_key(key) && valid(value) && valid(page) {
                    values.push((key, value, page));
                }
            }
        }
        let mut found = 0;
        for (key, value, page) in values {
            if let Some(kind) = kinds.get(key) {
                self.record("", key, Some((kind, value.to_owned())));
                if self.labels.get(key).is_some_and(Option::is_some) {
                    self.pages.insert(key.to_owned(), page.to_owned());
                    found += 1;
                }
            }
        }
        found
    }

    fn alignment<'a>(
        &mut self,
        prefix: &str,
        env: &str,
        rows: Vec<&str>,
        counters: &mut Counters<'a>,
        budget: &mut usize,
    ) {
        for row in rows {
            let target = if let Some((tag, _)) = super::numbering::tag(row) {
                super::numbering::literal_tag(tag).map(|value| ("equation", value))
            } else if env.ends_with('*') || row.contains(r"\nonumber") || row.contains(r"\notag") {
                None
            } else {
                *budget = budget.saturating_sub(counters.parent.len() + 1);
                if *budget == 0 {
                    return;
                }
                counters.step("equation")
            };
            let mut scan = row;
            while let Some(at) = scan.find('\\') {
                scan = &scan[at..];
                if let Some((key, tail)) = super::crossrefs::adjacent_label(scan) {
                    self.record(prefix, key, target.clone());
                    scan = tail;
                } else {
                    scan = command(scan).map_or(&scan[1..], |p| p.1);
                }
            }
        }
    }

    pub(in super::super) fn parent(&mut self, tex: &str) {
        self.add("", tex);
        if tex.contains(r"\bibitem") {
            self.bibliography = super::manual::Items::read(tex);
        }
    }

    pub(in super::super) fn add(&mut self, prefix: &str, mut s: &str) {
        if prefix.len() > 64 || !valid_key(prefix) {
            return;
        }
        if !prefix.is_empty() {
            self.prefixes.insert(prefix.into());
        }
        let mut counters = Counters::default();
        counters.parent.insert("subsection", "section");
        counters.parent.insert("subsubsection", "subsection");
        let mut scopes = Vec::new();
        let mut active = false;
        let mut current = None;
        let mut stack = Vec::new();
        let mut budget = 2_000_000usize;
        while !s.is_empty() && budget > 0 {
            if let Some(t) = opaque(s) {
                s = t;
                continue;
            }
            if active && (s.starts_with(r"\[") || s.starts_with("$$")) {
                if let Some((_, body, _, after)) = super::math(s) {
                    let row = super::strip_comments(body);
                    self.alignment(prefix, "equation*", vec![&row], &mut counters, &mut budget);
                    s = after;
                    continue;
                }
            }
            if let Some(super::Declaration {
                name,
                body,
                tail: rest,
                ..
            }) = declaration(s)
            {
                if let Some(key) = name.strip_prefix("the") {
                    // The conventional appendix notation repeats the reset
                    // counter in letters, e.g. \Alph{section}.\arabic{lemma}.
                    let familiar = counters.appendix
                        && counters.parent.get(key).is_some_and(|up| {
                            *up == if counters.book { "chapter" } else { "section" }
                                && body.trim() == format!(r"\Alph{{{up}}}.\arabic{{{key}}}")
                        });
                    // TeX counter increments are global. A format defined
                    // in a group is local, even across an included file.
                    counters.letters.remove(key);
                    counters.prefix.remove(key);
                    counters.unsupported.remove(key);
                    if body.trim() == format!(r"\Alph{{{key}}}") {
                        counters.letters.insert(key);
                    } else if let Some(prefix) = super::statements::literal_prefix(key, body)
                        .or_else(|| {
                            let prefix = body.trim().strip_suffix(&format!(r"\arabic{{{key}}}"))?;
                            let part = prefix.strip_suffix('.')?;
                            (!part.is_empty()
                                && part.len() <= 12
                                && part.bytes().all(|b| b.is_ascii_alphanumeric()))
                            .then_some(prefix)
                        })
                    {
                        counters.prefix.insert(key, prefix);
                    } else if !familiar {
                        counters.unsupported.insert(key);
                    }
                }
                s = rest;
                continue;
            }
            if active && s.starts_with(r"\csname ltx@label\endcsname") {
                if let Some((key, rest)) = super::crossrefs::adjacent_label(s) {
                    self.record(prefix, key, current.clone());
                    s = rest;
                    continue;
                }
            }
            let Some((cmd, t)) = command(s) else {
                s = &s[s.chars().next().unwrap().len_utf8()..];
                continue;
            };
            s = t;
            budget = budget.saturating_sub(1);
            match cmd {
                // Saving a class command does not execute it. In
                // particular \let\original\appendix must not turn all
                // chapter numbers into letters in a standalone section.
                "let" => {
                    if let Some((_, rest)) = command(t.trim_start()) {
                        s = rest.trim_start();
                        if let Some(rhs) = s.strip_prefix('=') {
                            s = rhs.trim_start();
                        }
                        if let Some((_, after)) = command(s) {
                            s = after;
                        }
                    }
                }
                "begingroup" if active => {
                    if scopes.len() >= 64
                        || counters.prefix.len()
                            + counters.unsupported.len()
                            + counters.letters.len()
                            > 512
                    {
                        return;
                    }
                    scopes.push((
                        counters.unsupported.clone(),
                        counters.prefix.clone(),
                        counters.letters.clone(),
                        current.clone(),
                    ));
                }
                "endgroup" if active => {
                    if let Some((unsupported, prefix, letters, previous)) = scopes.pop() {
                        (
                            counters.unsupported,
                            counters.prefix,
                            counters.letters,
                            current,
                        ) = (unsupported, prefix, letters, previous);
                    }
                }
                "documentclass" => {
                    if let Some((cls, tail)) = group(skip_option(t)) {
                        if cls.ends_with("book") || cls.ends_with("report") {
                            counters.book = true;
                            for kind in ["section", "figure", "table", "equation"] {
                                counters.parent.insert(kind, "chapter");
                            }
                        }
                        s = tail;
                    }
                }
                "newtheorem" => {
                    let star = t.starts_with('*');
                    let Some((env, t)) = group(t.trim_start_matches('*')) else {
                        continue;
                    };
                    let Some((_, tail)) = group(skip_option(t)) else {
                        continue;
                    };
                    s = skip_option(tail);
                    if star || env.is_empty() || env.len() > 80 || counters.alias.len() > 256 {
                        continue;
                    }
                    if let Some((other, _)) = option(t) {
                        let key = counters.alias.get(other).copied().unwrap_or(other);
                        counters.alias.insert(env, key);
                    } else {
                        counters.alias.insert(env, env);
                        if let Some((up, _)) = option(tail) {
                            counters.parent.insert(env, up);
                        }
                    }
                }
                "setcounter" | "addtocounter" | "numberwithin" | "counterwithin" => {
                    let Some((name, t)) = group(t) else {
                        continue;
                    };
                    let Some((v, rest)) = group(t) else {
                        continue;
                    };
                    s = rest;
                    if name.len() > 80 {
                        continue;
                    }
                    if cmd.ends_with("within") {
                        if counters.parent.len() <= 256 {
                            counters.parent.insert(name, v);
                        }
                    } else if let Ok(n) = v.trim().parse::<i32>() {
                        let slot = counters.count.entry(name).or_default();
                        *slot = if cmd == "setcounter" {
                            n
                        } else {
                            slot.saturating_add(n)
                        };
                    } else {
                        counters.unsupported.insert(name);
                    }
                }
                "begin" => {
                    let Some((env, rest)) = group(t) else {
                        continue;
                    };
                    s = rest;
                    if env == "document" {
                        active = true;
                        continue;
                    }
                    if !active {
                        continue;
                    }
                    // An explicit tag also applies to a preceding label.
                    // Reading an equation as one row keeps that order and
                    // avoids advancing the counter for a manual tag.
                    if matches!(env, "equation" | "equation*" | "displaymath") {
                        if let Some((body, after)) = super::environments::parts(rest, env) {
                            let kind = if env == "equation" {
                                "equation"
                            } else {
                                "equation*"
                            };
                            let clean = super::strip_comments(body);
                            self.alignment(prefix, kind, vec![&clean], &mut counters, &mut budget);
                            s = after;
                            continue;
                        }
                    }
                    if matches!(
                        env,
                        "align"
                            | "alignat"
                            | "gather"
                            | "eqnarray"
                            | "align*"
                            | "alignat*"
                            | "gather*"
                    ) {
                        if let Some((body, after)) = super::environments::parts(rest, env) {
                            let clean = super::strip_comments(body);
                            if let Some(rows) = super::alignment::rows(&clean) {
                                self.alignment(prefix, env, rows, &mut counters, &mut budget);
                                s = after;
                                continue;
                            }
                        }
                    }
                    if stack.len() > 96 {
                        break;
                    }
                    stack.push((env, current.clone()));
                    if counters.alias.contains_key(env) || env == "equation" {
                        budget = budget.saturating_sub(counters.parent.len());
                        current = counters.step(env);
                    } else if !matches!(
                        env,
                        "aligned" | "alignedat" | "split" | "gathered" | "center" | "minipage"
                    ) {
                        current = None;
                    }
                }
                "end" => {
                    let Some((env, rest)) = group(t) else {
                        continue;
                    };
                    if env == "document" {
                        break;
                    }
                    s = rest;
                    current = stack.pop().and_then(|(_, label)| label);
                }
                "appendix" if active => {
                    counters.appendix = true;
                    counters.count.insert("section", 0);
                    counters.count.insert("chapter", 0);
                }
                "chapter" | "section" | "subsection" | "subsubsection" if active => {
                    if t.starts_with('*') {
                        current = None;
                    } else {
                        budget = budget.saturating_sub(counters.parent.len());
                        current = counters.step(cmd);
                    }
                }
                "refstepcounter" if active => {
                    if let Some((key, rest)) = group(t) {
                        budget = budget.saturating_sub(counters.parent.len());
                        current = counters.step(key);
                        s = rest;
                    }
                }
                "caption" if active && !t.starts_with('*') => {
                    if let Some(kind) = stack.iter().rev().find_map(|(name, _)| match *name {
                        "figure" | "figure*" => Some("figure"),
                        "table" | "table*" => Some("table"),
                        _ => None,
                    }) {
                        budget = budget.saturating_sub(counters.parent.len() + 1);
                        current = counters.step(kind);
                        s = skip_option(t);
                    }
                }
                "tag" if active => {
                    if let Some((key, rest)) = group(t.trim_start_matches('*')) {
                        current =
                            super::numbering::literal_tag(key).map(|value| ("equation", value));
                        s = rest;
                    }
                }
                "label" if active => {
                    let Some((key, rest)) = group(skip_option(t)) else {
                        continue;
                    };
                    s = rest;
                    self.record(prefix, key, current.clone());
                }
                // An external chapter can change all subsequent counters.
                // The primary document remains fully editable in this case.
                "input" | "subfile" | "include" if active => break,
                _ => (),
            }
        }
    }
    pub(super) fn is_empty(&self) -> bool {
        self.labels.is_empty() && self.prefixes.is_empty()
    }
    pub(in super::super) fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.labels
            .iter()
            .filter_map(|(k, v)| v.as_ref().map(|(name, _)| (k.as_str(), name.as_str())))
    }
}

impl Document {
    // A common xr wrapper uses \@for to print a list, with a literal
    // \csname NAME@kind\endcsname table and a \ref for each label.
    // Only the loop data and literal names are read, never its program.
    pub(super) fn external_list<'s>(
        &mut self,
        cmd: &str,
        tail: &'s str,
        math: bool,
    ) -> Option<&'s str> {
        let (n, body) = self.macros.get(cmd)?;
        if *n != 1 || !body.contains(r"\@for") || !body.contains(":=#1") {
            return None;
        }
        let call = body.split_once(r"\noexpand")?.1;
        let (_, one) = self.macros.get(command(call.trim_start())?.0)?;
        if !one.contains(r"\ref{#1}") {
            return None;
        }
        let (_, table) = one.split_once(r"\csname")?;
        let (base, _) = table.trim_start().split_once('@')?;
        if !base.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        let (group, after) = group(tail)?;
        let mut values = vec![];
        let list = super::strip_comments(group);
        for key in list.split(',').map(str::trim) {
            if !valid_key(key) || values.len() >= 256 {
                return None;
            }
            let kind = key.split_once('-')?.1.split_once(':')?.0;
            let label = self
                .macros
                .get(&format!("{base}@{kind}"))
                .filter(|(n, s)| *n == 0 && s.chars().all(char::is_alphanumeric))
                .map(|x| x.1.clone())
                .or_else(|| {
                    self.external
                        .labels
                        .get(key)?
                        .as_ref()
                        .and_then(|(name, _)| self.theorems.get(name).cloned())
                })
                .unwrap_or_default();
            values.push((key, label));
        }
        for (i, (key, name)) in values.into_iter().enumerate() {
            let sep = if i == 0 { "" } else { "、" };
            let name = if name.is_empty() {
                String::new()
            } else {
                format!("{name} ")
            };
            if math {
                let number = self.math_reference(key, false);
                self.text
                    .push_str(&format!("\\text{{{sep}{name}{number}}}"));
            } else {
                self.text.push_str(sep);
                self.text.push_str(&name);
                self.reference(key, false);
            }
        }
        Some(after)
    }
    // An unprefixed external document cannot shadow a local destination.
    pub(super) fn external_number(&mut self, key: &str, page: bool) -> Option<String> {
        let pair = self.external.labels.get(key);
        if pair.is_none() && !self.external.prefixes.iter().any(|p| key.starts_with(p)) {
            return None;
        }
        if self.local_labels.contains(key) {
            return None;
        }
        if page {
            if let Some(folio) = self.external.pages.get(key) {
                self.notes.insert(super::FIXED_PAGES.into());
                return Some(folio.clone());
            }
        }
        if !page {
            if let Some(Some((_, value))) = pair {
                self.notes
                    .insert("外部参照は読み込んだ原稿の番号で固定。参照先の編集後は再変換".into());
                return Some(value.clone());
            }
        }
        if self.external.history.contains(key) {
            self.notes.insert("未解決の外部参照に旧ラベルの記録あり。対応表の external_reference_hints で参照先の行を確認".into());
        }
        let prefix = if page {
            super::PENDING_PAGE
        } else {
            PENDING_LABEL
        };
        let pending = format!("{prefix}{key}");
        if !self.pending.contains(&pending) {
            self.pending.push(pending);
        }
        Some("??".to_owned())
    }
    pub(super) fn external_ref(&mut self, key: &str, parens: bool, page: bool) -> bool {
        let Some(number) = self.external_number(key, page) else {
            return false;
        };
        let value = if parens {
            format!("({number})")
        } else {
            number
        };
        if valid_key(key) {
            let command = if page {
                "external_page"
            } else {
                "external_ref"
            };
            self.emit(format!("\\{command}(\"{key}\",\"{value}\")"));
        } else {
            self.text.push_str("??");
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_in_external_equations_do_not_advance_the_counter() {
        let mut c = Catalog::default();
        c.add(
            "P:",
            r"\documentclass{amsart}
        \begin{document}
        \begin{equation}x=0\label{first}\end{equation}
        \begin{equation}\label{star}x=1\tag{$*$}\end{equation}
        \begin{equation*}x=2\tag{BI$_1$}\label{idx}\end{equation*}
        \[\label{early}x=2\tag{BI$_{12}$}\]
        $$x=0\tag*{A-*}\label{late}$$
        \begin{align}q&=3\tag*{\(*\)}\label{q}\\ y&=4\label{second}\end{align}
        \begin{equation}z=5\label{third}\end{equation}
        \end{document}",
        );
        for (key, value) in [
            ("first", "1"),
            ("star", "∗"),
            ("idx", "BI₁"),
            ("early", "BI₁₂"),
            ("late", "A-*"),
            ("q", "∗"),
            ("second", "2"),
            ("third", "3"),
        ] {
            assert_eq!(
                c.labels
                    .get(&format!("P:{key}"))
                    .and_then(Option::as_ref)
                    .map(|v| v.1.as_str()),
                Some(value),
                "{key}"
            );
        }
    }
    #[test]
    fn standalone_label_numbers_and_pages_keep_their_distinct_keys() {
        let doc = Document::parse(
            r"\documentclass{amsart}
            \newlabel{P:thm}{{A.1}{15}{}{}{}}
            \newlabel{P:eq}{{4}{??}{}{}{}}
            \begin{document}
            See \ref*{P:thm}, page \pageref*{P:thm}, equation \eqref{P:eq} on page \pageref{P:eq}.
            \end{document}",
            false,
        )
        .unwrap();
        for call in [
            r#"\external_ref("P:thm","A.1")"#,
            r#"\external_page("P:thm","15")"#,
            r#"\external_ref("P:eq","(4)")"#,
            r#"\external_page("P:eq","??")"#,
        ] {
            assert!(
                doc.markers.iter().any(|item| item == call),
                "{:?}",
                doc.markers
            );
        }
        let mut cat = Catalog::default();
        assert!(cat.standalone(r"{x}{{\input{file}}{9}{}{}{}}").is_none());
        assert!(cat.is_empty());
        cat.standalone(r"{x}{{3}{2}{}{}{}}").unwrap();
        cat.standalone(r"{x}{{4}{9}{}{}{}}").unwrap();
        assert!(cat.labels["x"].is_none() && !cat.pages.contains_key("x"));
    }
    #[test]
    fn an_appendix_alias_is_not_an_appendix_boundary() {
        let mut c = Catalog::default();
        c.add(
            "",
            r"\documentclass{jsarticle}
            \let\original\appendix
            \renewcommand{\appendix}{\original\gdef\thesection{\Alph{section}}}
            \newtheorem{lemma}{Lemma}[section]
            \begin{document}
            \section{Main}\label{main}
            \let\old = \section
            \let \saved = \appendix
            \section{Methods}\label{method}
            \begin{lemma}\label{l}Proof.\end{lemma}
            \appendix\section{Data}\label{data}
            \section{Proofs}\label{proofs}\end{document}",
        );
        for (k, n) in [
            ("main", "1"),
            ("method", "2"),
            ("l", "2.1"),
            ("data", "A"),
            ("proofs", "B"),
        ] {
            assert_eq!(c.labels[k].as_ref().unwrap().1, n, "{k}");
        }
    }

    #[test]
    fn external_equations_restart_at_each_shared_statement() {
        let mut c = Catalog::default();
        c.add(
            "ext-",
            r"\newtheorem{itemno}{Item}\newtheorem{lem}[itemno]{Lemma}
            \renewcommand{\theitemno}{P\arabic{itemno}}
            \numberwithin{equation}{itemno}
            \begin{document}
            \begin{itemno}\label{first}A\end{itemno}
            \begin{equation}\label{a}x=1\end{equation}
            \begin{equation}\label{b}y=2\end{equation}
            \begin{lem}\label{next}B\end{lem}
            \begin{equation}\label{c}z=3\end{equation}
            \end{document}",
        );
        for (key, number) in [
            ("ext-first", "P1"),
            ("ext-a", "P1.1"),
            ("ext-b", "P1.2"),
            ("ext-next", "P2"),
            ("ext-c", "P2.1"),
        ] {
            assert_eq!(c.labels[key].as_ref().unwrap().1, number);
        }
    }

    #[test]
    fn external_numbers_and_ambiguous_labels() {
        let mut c = Catalog::default();
        c.add(
            "p-",
            r"\newtheorem{thm}{Theorem}[section]
            \newtheorem{lem}[thm]{Lemma}\numberwithin{equation}{section}
            \begin{document}\section{One}
            % \section{bogus}
            \begin{lem}\label{l}x\end{lem}
            \begin{thm}\label{t}\begin{equation}\label{e}x\end{equation}\end{thm}
            \section{Two}\label{b}\begin{thm}\label{t2}\end{thm}
            \appendix\section{Appendix}\label{a}\label{b}\end{document}",
        );
        for (k, n) in [
            ("p-l", "1.1"),
            ("p-t", "1.2"),
            ("p-e", "1.1"),
            ("p-t2", "2.1"),
            ("p-a", "A"),
        ] {
            assert_eq!(c.labels[k].as_ref().unwrap().1, n);
        }
        assert!(c.labels["p-b"].is_none());
    }
}

#[cfg(test)]
#[test]
fn interlude_counter_format_does_not_leak_into_the_next_chapter() {
    let mut c = Catalog::default();
    c.parent(
        r"\documentclass{jsbook}\newtheorem{theorem}{定理}[section]
\begin{document}
\chapter{One}\section{Before}
\begingroup
\chapter*{Interlude}\setcounter{section}{0}
\renewcommand{\thesection}{A.\arabic{section}}
\section{Middle}\begin{theorem}\label{middle}x\end{theorem}
\endgroup
\chapter{Two}\section{After}
\begin{theorem}\label{last}y\end{theorem}
\end{document}",
    );
    assert_eq!(c.labels["middle"].as_ref().unwrap().1, "A.1.1");
    assert_eq!(c.labels["last"].as_ref().unwrap().1, "2.1.1");
}

#[test]
fn frozen_references_require_literal_numbers_and_a_matching_kind() {
    let source = r"\expandafter\gdef\csname r@def:old\endcsname{{6.2}{35}{}{definition.6.2}{}}
\expandafter\gdef\csname r@def:old@cref\endcsname{{[theorem][2][6]6.2}{[1][35][]35}}
\expandafter\gdef\csname r@def:absent\endcsname{{1.1}{2}{}{}{}}
\expandafter\gdef\csname r@def:dynamic\endcsname{{\arabic{section}}{2}{}{}{}}
\expandafter\gdef\csname r@def:dynamic@cref\endcsname{{[section][1][]}{[1][2][]2}}";
    let mut cat = Catalog::default();
    assert_eq!(cat.frozen_references(source), 1);
    assert_eq!(cat.pages["def:old"], "35");
    assert_eq!(
        cat.labels["def:old"],
        Some(("theorem".into(), "6.2".into()))
    );
    assert_eq!(cat.labels.len(), 1);
}
