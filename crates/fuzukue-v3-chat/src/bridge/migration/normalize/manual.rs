//! Keep the author's order, display labels and citation links for a
//! local thebibliography. A manual entry is a normal editable paragraph.
use super::{command, group, opaque, option, skip_option, BTreeMap, Document, Result};

#[derive(Default, Clone)]
pub(super) struct Items(BTreeMap<String, (usize, String)>);

// Only a declaration at the start of the environment applies to
// the complete list. A command inside a title or item is local.
pub(super) fn opening<'a>(
    body: &'a str,
    class: Option<&super::jsclasses::Japanese>,
    compact: bool,
    english: bool,
    amsplain: bool,
    sample: &str,
) -> (String, &'a str) {
    let js = class.is_some();
    let name = if js {
        "reference_section"
    } else {
        "reference_list"
    };
    let title = class.map_or_else(
        || {
            if english {
                "References"
            } else {
                "参考文献"
            }
            .to_owned()
        },
        |j| super::verbatim::quoted(&j.reference_name, false),
    );
    let size = if js && compact { "compact=true, " } else { "" };
    let style = if amsplain { "style=\"amsplain\", " } else { "" };
    // This argument reserves label space even if the author has not
    // entered all the references yet. Do not evaluate TeX in the sample.
    let width = if plain_label(sample) {
        format!(
            r#"widest="{}", "#,
            super::verbatim::quoted(&label(sample), false)
        )
    } else {
        String::new()
    };
    let mut entries = body;
    let mut align = "";
    let mut gap = String::new();
    loop {
        if js && gap.is_empty() {
            if let Some((option, rest)) = item_gap(entries) {
                gap = format!("{option}, ");
                entries = rest;
                continue;
            }
        }
        if !align.is_empty() {
            break;
        }
        (align, entries) = match command(entries.trim_start()) {
            Some(("raggedright", rest)) => ("align=\"left\", ", rest),
            Some(("raggedleft", rest)) => ("align=\"right\", ", rest),
            Some(("centering", rest)) => ("align=\"center\", ", rest),
            _ => break,
        };
    }
    (
        format!(r#"\{name}({style}{size}{width}{align}{gap}"{title}"){{"#),
        entries,
    )
}

// A baselineskip is relative to the font in this list. Keep its factor
// instead of converting it to points using the document's initial size.
fn item_gap(body: &str) -> Option<(String, &str)> {
    let (amount, tail) = match command(body.trim_start())? {
        ("setlength", rest) => {
            let (key, rest) = super::arg(rest)?;
            if key.trim() != r"\itemsep" {
                return None;
            }
            let (amount, tail) = group(rest)?;
            (amount.trim(), Some(tail))
        }
        ("itemsep", rest) => {
            let rest = rest.trim_start();
            (rest.strip_prefix('=').unwrap_or(rest).trim_start(), None)
        }
        _ => return None,
    };
    let end = amount
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, '+' | '-' | '.'))
        .unwrap_or(amount.len());
    let (number, unit) = amount.split_at(end);
    let unit = unit.trim_start();
    let (key, rest) = if let Some(rest) = unit.strip_prefix(r"\baselineskip") {
        ("itemsep_lines", rest)
    } else {
        ("itemsep", unit.strip_prefix("pt")?)
    };
    let rest = if let Some(tail) = tail {
        if !rest.trim().is_empty() {
            return None;
        }
        tail
    } else {
        if rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '@')
            || rest.trim_start().starts_with("plus")
            || rest.trim_start().starts_with("minus")
        {
            return None;
        }
        match command(rest.trim_start()) {
            Some(("relax", tail)) => tail,
            _ => rest,
        }
    };
    let n = match (key, number) {
        ("itemsep_lines", "" | "+") => 1.0,
        ("itemsep_lines", "-") => -1.0,
        _ => number.parse::<f64>().ok()?,
    };
    (-72.0..=72.0)
        .contains(&n)
        .then(|| (format!("{key}={}", super::theme::native::number(n)), rest))
}

fn plain_label(value: &str) -> bool {
    value.len() <= 100
        && !value.trim().is_empty()
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || " .-,:+;()–—".contains(c))
}

// A PDF bookmark can name the bibliography itself. Its real heading
// stays inside the list so that the importer assigns the usual label
// and the page footer and the source map point to the same place.
pub(super) fn labelled(body: &str, compact: bool) -> (String, &str) {
    let mut options = Vec::new();
    if compact {
        options.push("compact=true".to_owned());
    }
    let mut entries = body;
    if let Some((gap, rest)) = item_gap(body) {
        options.push(gap);
        entries = rest;
    }
    let args = if options.is_empty() {
        String::new()
    } else {
        format!("({})", options.join(", "))
    };
    (format!("\\bibliography_section{args}{{"), entries)
}

impl Items {
    pub(super) fn read(body: &str) -> Self {
        let mut items = BTreeMap::new();
        let mut active = false;
        let mut number = 0;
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
                    number = 0;
                }
                if active && cmd == "bibitem" {
                    let Some((key, rest)) = group(skip_option(t)) else {
                        return Self::default();
                    };
                    if key.is_empty() || key.len() > 150 || items.contains_key(key) {
                        return Self::default();
                    }
                    let i = items.len() + 1;
                    // \@lbibitem passes a label directly to \item. Only
                    // an unlabelled \bibitem steps the list counter. The
                    // source ordinal still disambiguates generated IDs.
                    let value = if let Some((label, _)) = option(t) {
                        label.to_owned()
                    } else {
                        number += 1;
                        number.to_string()
                    };
                    if !plain_label(&value) {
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

    pub(super) fn labels(&self, keys: &str) -> Option<String> {
        let names = keys
            .split(',')
            .map(|s| self.0.get(s.trim()).map(|(_, v)| label(v)))
            .collect::<Option<Vec<_>>>()?;
        Some(names.join(", "))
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

fn label(s: &str) -> String {
    s.replace("---", "—").replace("--", "–")
}

pub(super) fn author_year(preamble: &str) -> Option<&'static str> {
    let packages = preamble
        .split(r"\usepackage")
        .skip(1)
        .chain(preamble.split(r"\RequirePackage").skip(1));
    let opts = packages
        .filter_map(|s| {
            let (options, after) = option(s).unwrap_or(("", s));
            let names = group(after)?.0;
            names
                .split(',')
                .any(|n| n.trim() == "natbib")
                .then_some(options)
        })
        .next()?;
    if let Some((_, rest)) = preamble.rsplit_once(r"\bibpunct") {
        let ([open, close, sep, mode, join, years], _) = super::ams::groups(skip_option(rest))?;
        return match [open, close, sep, mode, join, years] {
            ["[", "]", ",", "a", "", ","] => Some("author-year-square"),
            ["(", ")", ";", "a", ",", ","] => Some("author-year"),
            _ => None,
        };
    }
    if opts
        .split(',')
        .any(|s| matches!(s.trim(), "numbers" | "super" | "square" | "curly" | "angle"))
    {
        return None;
    }
    Some("author-year")
}

pub(super) struct Separation {
    pub name: &'static str,
    pub value: f64,
}

/// Capture the author's label sample and the local item separation,
/// before the generic length reader discards them.
pub(super) fn slide_list<'a>(tail: &'a str, style: Option<&'static str>) -> (String, &'a str) {
    let (sample, rest) = group(tail).unwrap_or(("", tail));
    let sample = super::verbatim::quoted(&label(sample), false);
    let style = style
        .map(|s| format!(r#"style = "{s}", "#))
        .unwrap_or_default();
    let (sep, rest) = separation(rest)
        .filter(|(v, _)| v.name == "itemsep")
        .map_or((String::new(), rest), |(n, t)| {
            (
                format!("itemsep = {}, ", super::theme::native::number(n.value)),
                t,
            )
        });
    (
        format!(r#"\thebibliography({style}{sep}"{sample}"){{"#),
        rest,
    )
}

pub(super) fn separation(rest: &str) -> Option<(Separation, &str)> {
    let ("setlength", t) = command(rest.trim_start())? else {
        return None;
    };
    let (key, t) = super::arg(t)?;
    if key.trim() != r"\itemsep" {
        return None;
    }
    let (length, after) = group(t)?;
    let (name, length) = if let Some(n) = length.trim().strip_suffix("mm") {
        ("itemsep_mm", n)
    } else {
        ("itemsep", length.trim().strip_suffix("ex")?)
    };
    let value = length.trim().parse::<f64>().ok()?;
    (0.0..=12.)
        .contains(&value)
        .then_some((Separation { name, value }, after))
}

impl Document {
    pub(super) fn author_year_style(&self) -> Option<&'static str> {
        let style = self.layout.screen.author_year?;
        ((self.stock_deck() || self.layout.flowing)
            && self.manual.active()
            && self.manual.0.values().all(|(_, v)| {
                v.split_once('(')
                    .is_some_and(|(author, year)| !author.trim().is_empty() && year.ends_with(')'))
            }))
        .then_some(style)
    }

    pub(super) fn manual_author(&mut self, command: &str, key: &str) -> bool {
        if self.author_year_style().is_none() {
            return false;
        }
        let Some((i, _)) = self.manual.0.get(key.trim()) else {
            return false;
        };
        let id = reference(key.trim(), *i);
        let call = match command {
            "citeauthor" => format!(r#"\cited_author("{id}")"#),
            "citeyear" => format!(r#"\cited_year("{id}")"#),
            "byline" => format!(r#"\cited_author(brackets = true, "{id}")"#),
            _ => return false,
        };
        self.emit(call);
        true
    }
    pub(super) fn manual_work(&mut self, key: &str) -> bool {
        if let Some((i, name)) = self.manual.0.get(key) {
            let key = reference(key, *i);
            let name = label(name);
            self.emit(format!(r#"\bibitem("{key}", "{name}")"#));
            true
        } else {
            false
        }
    }

    // A citation at the end of a formula is editable prose. Leave
    // the key live so a later edit of \bibitem also updates the slide.
    pub(super) fn cited_display(&mut self, body: &str, depth: usize) -> Result<bool> {
        if !self.manual.active() || !body.contains(r"\cite") {
            return Ok(false);
        }
        let Some((formula, note)) = body.rsplit_once(r"\text") else {
            return Ok(false);
        };
        let Some((note, suffix)) = group(note) else {
            return Ok(false);
        };
        let Some(("cite", args)) = command(note.trim()) else {
            return Ok(false);
        };
        let Some((keys, rest)) = group(skip_option(args)) else {
            return Ok(false);
        };
        // Yuami exports the punctuation inside \text along with the cite.
        // Keep the citation live on reimport regardless of which side of
        // the closing brace holds the single punctuation mark.
        let suffix = match (rest.trim(), suffix.trim()) {
            ("", end) | (end, "") => end,
            _ => return Ok(false),
        };
        if !matches!(suffix, "" | "." | "," | "。" | "、" | "．" | "，")
            || !keys
                .split(',')
                .all(|s| self.manual.0.contains_key(s.trim()))
        {
            return Ok(false);
        }
        let mut formula = formula.trim();
        let mut gap = "";
        for space in [r"\qquad", r"\quad"] {
            if let Some(expr) = formula.strip_suffix(space) {
                gap = space;
                formula = expr.trim_end();
                break;
            }
        }
        if formula.is_empty()
            || formula.contains(['&', '$'])
            || formula.contains(r"\begin")
            || formula.contains(r"\tag")
            || formula.contains(r"\label")
            || formula.contains(r"\\")
            || formula.matches('{').count() != formula.matches('}').count()
        {
            return Ok(false);
        }
        self.paragraph();
        self.emit(r"\displayline[");
        self.formula("$", formula, "$")?;
        if !gap.is_empty() {
            self.emit(format!("{gap}()"));
        }
        self.manual_cite(keys, option(args).map(|p| p.0), depth)?;
        self.text.push_str(suffix);
        self.emit("]");
        self.paragraph();
        Ok(true)
    }

    pub(super) fn manual_cite(
        &mut self,
        keys: &str,
        loc: Option<&str>,
        depth: usize,
    ) -> Result<bool> {
        self.manual_group(keys, loc, depth, false)
    }

    pub(super) fn manual_group(
        &mut self,
        keys: &str,
        loc: Option<&str>,
        depth: usize,
        parenthetical: bool,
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
            if !parenthetical && loc.is_none_or(str::is_empty) {
                self.emit(format!(r#"\citation("{key}")"#));
                return Ok(true);
            }
        }
        self.emit(if parenthetical {
            r"\parenthetical["
        } else {
            r"\citations["
        });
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
