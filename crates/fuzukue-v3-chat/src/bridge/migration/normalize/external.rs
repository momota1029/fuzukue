//! Recover literal cross-document numbers from sources in the project.
//! Keep external labels separate. Never use an auxiliary file as input,
//! follow its links, or infer a number from the spelling of a key.
use super::{
    command, declaration, group, opaque, option, skip_option, BTreeMap, BTreeSet, Document,
};

#[derive(Clone, Default)]
pub(in super::super) struct Catalog {
    labels: BTreeMap<String, Option<(String, String)>>,
    prefixes: BTreeSet<String>,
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
            let v = if self.appendix && counter == if self.book { "chapter" } else { "section" } {
                if !(1..=26).contains(&n) {
                    return None;
                }
                char::from(b'A' + n as u8 - 1).to_string()
            } else {
                n.to_string()
            };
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
        let mut active = false;
        let mut current = None;
        let mut stack = Vec::new();
        let mut budget = 2_000_000usize;
        while !s.is_empty() && budget > 0 {
            if let Some(t) = opaque(s) {
                s = t;
                continue;
            }
            if let Some(super::Declaration {
                name, tail: rest, ..
            }) = declaration(s)
            {
                if let Some(key) = name.strip_prefix("the") {
                    counters.unsupported.insert(key);
                }
                s = rest;
                continue;
            }
            let Some((cmd, t)) = command(s) else {
                s = &s[s.chars().next().unwrap().len_utf8()..];
                continue;
            };
            s = t;
            budget = budget.saturating_sub(1);
            match cmd {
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
                    if stack.len() > 96 {
                        break;
                    }
                    stack.push(current.clone());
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
                    current = stack.pop().unwrap_or(None);
                }
                "appendix" => {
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
                "tag" if active => {
                    if let Some((key, rest)) = group(t.trim_start_matches('*')) {
                        current = valid_key(key).then(|| ("equation", key.to_owned()));
                        s = rest;
                    }
                }
                "label" if active => {
                    let Some((key, rest)) = group(skip_option(t)) else {
                        continue;
                    };
                    s = rest;
                    if !valid_key(key) || key.is_empty() || self.labels.len() >= 40000 {
                        continue;
                    }
                    let pair = current
                        .as_ref()
                        .map(|(name, v)| (name.to_string(), v.clone()));
                    self.labels
                        .entry(format!("{prefix}{key}"))
                        .and_modify(|p| *p = None)
                        .or_insert(pair);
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
    pub(super) fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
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
                let number = self.math_reference(key);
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
        if !page {
            if let Some(Some((_, value))) = pair {
                self.notes
                    .insert("外部参照は読み込んだ原稿の番号で固定。参照先の編集後は再変換".into());
                return Some(value.clone());
            }
        }
        let pending = format!("外部{}参照: {key}", if page { "ページ" } else { "" });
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
            self.emit(format!("\\tex_external(\"{key}\",\"{value}\")"));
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
