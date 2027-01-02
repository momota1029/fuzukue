//! A literal \newtheorem declaration owns a counter, shares one, or
//! restarts inside a section or chapter. A marked heading remains inside
//! its first paragraph, including math and its reference destination.
use super::{finish::Change, group, jsclasses, option, verbatim, BTreeMap, Document, Result};
use serde_json::Value;

pub(super) mod design;

// amsthm supplies the punctuation and the italic shape separately. Only
// lift \textup into a heading option when it covers the complete title.
// A reference, formula or adjoining text still needs the rich title.
pub(super) fn proof_title(value: &str) -> Option<(String, bool)> {
    // The environment and amsthm's inner \item can each strip one
    // protective group around a title containing a closing bracket.
    let mut value = value.trim();
    for _ in 0..2 {
        let Some((inner, "")) = group(value) else {
            break;
        };
        value = inner.trim();
    }
    if let Some(("textup", tail)) = super::command(value) {
        let (body, rest) = group(tail)?;
        return rest
            .trim()
            .is_empty()
            .then_some((jsclasses::heading(body)?, true));
    }
    let text = jsclasses::heading(value)?;
    (!value.ends_with(['.', '!', '?'])).then_some((text, false))
}

#[test]
fn only_plain_complete_proof_titles_become_string_arguments() {
    for (value, title, upright) in [
        (r"\textup{[First case]}", "[First case]", true),
        (r"{\textup {Proof?}}", "Proof?", true),
        (r"{{A [third] case}}", "A [third] case", false),
        ("Other proof", "Other proof", false),
    ] {
        assert_eq!(proof_title(value), Some((title.to_owned(), upright)));
    }
    for rich in [
        r"\textup{Part} of the proof",
        r"\textup{Proof of Lemma~\ref{lem:left}}",
        r"\textup{Case $x=0$}",
        r"\textup{A}\textit{B}",
        r"\textup{A",
        r"\textupper{B}",
        r"Regular?",
    ] {
        assert_eq!(proof_title(rich), None, "{rich}");
    }
}

#[derive(Default)]
pub(super) struct Statements {
    declarations: BTreeMap<String, (String, String)>,
    prefixes: BTreeMap<String, String>,
    equation_parent: Option<String>,
    // aliascnt gives one number series several independent reference names.
    // Resolve a live owner at declaration time, without following a graph
    // of commands from the input when a reference is printed.
    aliases: BTreeMap<String, String>,
    reference_kinds: BTreeMap<String, String>,
    saved_controls: BTreeMap<String, String>,
    heading_appendix: Option<String>,
    current_style: Option<String>,
    styles: BTreeMap<String, String>,
    designs: BTreeMap<String, design::Design>,
    blocks: BTreeMap<usize, (String, String)>,
    variants: BTreeMap<usize, &'static str>,
    named: BTreeMap<usize, (String, Option<String>)>,
    continued: super::BTreeSet<usize>,
    steps: BTreeMap<usize, StepHeading>,
    proof: Option<(String, bool)>,
    pub(super) proof_heading_depth: Option<usize>,
}

pub(super) struct StepHeading {
    pub command: String,
    pub ink: Option<[u8; 3]>,
    pub gap: bool,
    pub run_in: bool,
}

impl StepHeading {
    // The source map includes any trailing newlines in the theorem item.
    // Replace that suffix in one edit so the next item's start is exact.
    fn inline(&self, old: &str, body: usize, end: usize, changes: &mut Vec<Change>) -> bool {
        let Some(title) = old
            .get(body..end)
            .and_then(|s| s.trim_end_matches('\n').strip_suffix('}'))
            .map(str::trim_end)
        else {
            return false;
        };
        if title.is_empty() || title.contains("\n\n") || title.contains("$$") {
            return false;
        }
        let next = &old[end..];
        let inline = self.run_in
            && (next.starts_with(char::is_alphanumeric)
                || next.starts_with(['「', '『', '（', '(', '"'])
                || next.starts_with('$') && !next.starts_with("$$")
                || [
                    r"\strong[",
                    r"\emph[",
                    r"\number_ref:",
                    r"\textcolor(",
                    r"\link(",
                ]
                .iter()
                .any(|prefix| next.starts_with(prefix)));
        changes.push(Change {
            start: body + title.len(),
            end,
            insert: if inline { "]" } else { "]\n\n" }.to_owned(),
        });
        true
    }

    fn options(&self, within: &str) -> String {
        let mut opts = String::new();
        if let Some([r, g, b]) = self.ink {
            opts.push_str(&format!("ink=({r},{g},{b}), "));
        }
        if within != "document" {
            opts.push_str(&format!("within=\"{within}\", "));
        }
        if !self.gap {
            opts.push_str("gap=false, ");
        }
        opts
    }
}

// Compare literal TeX tokens, retaining control-word boundaries such as
// \csname the... . Neither expansion nor a search for substrings is safe
// when deciding whether a definition may be replaced by a class option.
fn heading_format(body: &str, nested: bool) -> bool {
    fn tokens(mut s: &str) -> impl Iterator<Item = &str> {
        std::iter::from_fn(move || {
            s = s.trim_start();
            let n = match super::command(s) {
                Some((_, rest)) => s.len() - rest.len(),
                None => s.chars().next()?.len_utf8(),
            };
            let (head, rest) = s.split_at(n);
            s = rest;
            Some(head)
        })
    }
    let pattern =
        r"\expandafter\ifx\csname #1\endcsname\section 付録\fi\csname the#1\endcsname\quad";
    if nested {
        tokens(body).eq(tokens(&pattern.replace('#', "##")))
    } else {
        tokens(body).eq(tokens(pattern))
    }
}

// In a re-import the two local definitions follow \appendix directly.
// Consume both, or neither, so a different heading format stays visible.
pub(super) fn appendix_heading_settings(text: &str) -> Option<&str> {
    let section = super::declaration(text.trim_start())?;
    if section.cmd != "renewcommand"
        || section.name != "thesection"
        || section.count != 0
        || section.body.trim() != r"\Alph{section}"
    {
        return None;
    }
    let text = section.tail.trim_start().strip_prefix(r"\makeatletter")?;
    let format = super::declaration(text.trim_start())?;
    if format.cmd != "renewcommand"
        || format.name != "@seccntformat"
        || format.count != 1
        || format.default.is_some()
        || !heading_format(&super::strip_comments(format.body), false)
    {
        return None;
    }
    let ("makeatother", rest) = super::command(format.tail.trim_start())? else {
        return None;
    };
    Some(rest)
}

// P\arabic{item} changes the printed form of the counter, not the
// shared series. Never execute a macro or substitute another counter.
pub(super) fn literal_prefix<'a>(series: &str, body: &'a str) -> Option<&'a str> {
    let (prefix, number) = body.trim().split_once(r"\arabic")?;
    let (counter, tail) = group(number)?;
    (tail.is_empty()
        && counter == series
        && !prefix.is_empty()
        && prefix.bytes().all(|b| b.is_ascii_alphabetic()))
    .then_some(prefix)
}

impl Statements {
    pub(super) fn reindex(&mut self, position: impl Fn(usize) -> usize) {
        self.blocks = std::mem::take(&mut self.blocks)
            .into_iter()
            .map(|(at, v)| (position(at), v))
            .collect();
        self.variants = std::mem::take(&mut self.variants)
            .into_iter()
            .map(|(at, v)| (position(at), v))
            .collect();
        self.steps = std::mem::take(&mut self.steps)
            .into_iter()
            .map(|(at, v)| (position(at), v))
            .collect();
        self.named = std::mem::take(&mut self.named)
            .into_iter()
            .map(|(at, v)| (position(at), v))
            .collect();
        // Page links and other deferred fields can change the length
        // of text before the statement. Move the closing boundary too.
        self.continued = std::mem::take(&mut self.continued)
            .into_iter()
            .map(position)
            .collect();
    }

    pub(super) fn new_style(&mut self, fields: [&str; 9]) -> bool {
        let Some(style) = design::Design::read(fields) else {
            return false;
        };
        self.designs.insert(fields[0].to_owned(), style);
        true
    }

    pub(super) fn use_builtin_styles(&mut self) -> bool {
        let before = self.styles.len();
        self.styles
            .retain(|_, name| !self.designs.contains_key(name));
        self.styles.len() != before
    }

    pub(super) fn style(&mut self, value: &str) {
        let name = value.trim();
        self.current_style = (matches!(name, "definition" | "remark")
            || self.designs.contains_key(name))
        .then(|| name.to_owned());
    }

    pub(super) fn alias(&mut self, alias: &str, owner: &str) {
        if alias.is_empty()
            || alias.len() > 64
            || !alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || self.declarations.contains_key(alias)
            || self.aliases.contains_key(alias)
        {
            return;
        }
        let root = self.aliases.get(owner).map_or(owner, String::as_str);
        let Some((_, series)) = self.declarations.get(root) else {
            return;
        };
        if !series.starts_with("texstar-") {
            self.aliases.insert(alias.to_owned(), root.to_owned());
        }
    }

    pub(super) fn declare(
        &mut self,
        kind: &str,
        title: &str,
        shared: Option<&str>,
        within: Option<&str>,
        star: bool,
    ) {
        if kind.is_empty()
            || kind.len() > 64
            || !kind
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'*'))
        {
            return;
        }
        let Some(title) = jsclasses::heading(title) else {
            return;
        };
        let mut reference_kind = None;
        let family = if star {
            format!("texstar-{kind}")
        } else if let Some(name) = shared {
            let root = if let Some(owner) = self.aliases.get(name) {
                reference_kind = Some(name);
                owner.as_str()
            } else {
                name
            };
            let Some((_, family)) = self.declarations.get(root) else {
                return;
            };
            family.clone()
        } else {
            let prefix = match within {
                None => "texdoc",
                Some("section") => "texsec",
                Some("chapter") => "texchap",
                _ => return,
            };
            format!("{prefix}-{kind}")
        };
        if let Some(alias) = reference_kind {
            self.reference_kinds.insert(kind.into(), alias.into());
        } else {
            self.reference_kinds.remove(kind);
        }
        // A shared counter does not imply a shared theorem style.
        if let Some(style) = self.current_style.clone() {
            self.styles.insert(kind.to_owned(), style);
        } else {
            self.styles.remove(kind);
        }
        self.declarations.insert(kind.into(), (title, family));
    }

    fn document_series(&self, name: &str) -> bool {
        !matches!(name, "document" | "section" | "chapter" | "equation")
            && name.bytes().all(|b| b.is_ascii_alphabetic())
            && self
                .declarations
                .get(name)
                .is_some_and(|(_, family)| family.strip_prefix("texdoc-") == Some(name))
    }

    pub(super) fn within<'s>(&mut self, cmd: &str, args: &'s str) -> Option<&'s str> {
        if !matches!(cmd, "numberwithin" | "counterwithin" | "counterwithout") {
            return None;
        }
        let (counter, args) = group(args)?;
        let (parent, tail) = group(args)?;
        if counter == "equation" {
            self.equation_parent = (cmd != "counterwithout" && self.document_series(parent))
                .then(|| parent.to_owned());
        }
        Some(tail)
    }

    // Only used environments have a corresponding newtheorem in the
    // draft. Its owner need not appear in the body when siblings share it.
    pub(super) fn bind_counters(&mut self, js: Option<&mut jsclasses::Japanese>) -> bool {
        if self.prefixes.is_empty() && self.equation_parent.is_none() {
            return false;
        }
        let Some(js) = js.filter(|js| js.supports_statement_counters()) else {
            self.prefixes.clear();
            return false;
        };
        let used = self
            .blocks
            .values()
            .filter_map(|(_, family)| family.strip_prefix("texdoc-"))
            .collect::<super::BTreeSet<_>>();
        self.prefixes.retain(|name, _| used.contains(name.as_str()));
        if let Some(name) = self.equation_parent.as_deref().filter(|s| used.contains(s)) {
            js.statement_equations(name);
            return true;
        }
        false
    }

    pub(super) fn prefix_settings(&self) -> impl Iterator<Item = String> + '_ {
        self.prefixes
            .iter()
            .map(|(series, prefix)| format!(r#"\counter_prefix("{series}", "{prefix}")"#))
    }

    // A jsarticle can save \appendix, then restore plain letters in
    // \thesection and move 付録 to \@seccntformat. Only recognize a
    // literal wrapper around the saved command. Never execute its body.
    pub(super) fn counter_format(&mut self, decl: &super::Declaration<'_>) {
        if let Some(series) = decl.name.strip_prefix("the") {
            if series == "equation" {
                self.equation_parent = None;
            }
            self.prefixes.remove(series);
            if decl.cmd == "renewcommand" && decl.count == 0 && self.document_series(series) {
                if let Some(prefix) = literal_prefix(series, decl.body) {
                    self.prefixes.insert(series.into(), prefix.into());
                }
            }
        }
        self.alphabetic(decl.name, decl.body);
        if self
            .saved_controls
            .get(decl.name)
            .is_some_and(|s| s == "appendix")
        {
            self.saved_controls.remove(decl.name);
        }
        if decl.name != "appendix" {
            return;
        }
        self.heading_appendix = None;
        if decl.cmd != "renewcommand" || decl.count != 0 {
            return;
        }
        let body = super::strip_comments(decl.body);
        let Some((original, rest)) = super::command(body.trim_start()) else {
            return;
        };
        let Some(rest) = rest.trim_start().strip_prefix(r"\gdef\thesection") else {
            return;
        };
        let Some((number, rest)) = group(rest) else {
            return;
        };
        let Some((format, tail)) = rest
            .trim_start()
            .strip_prefix(r"\gdef\@seccntformat##1")
            .and_then(group)
        else {
            return;
        };
        if matches!(number.trim(), r"\@Alph\c@section" | r"\Alph{section}")
            && tail.trim().is_empty()
            && heading_format(format, true)
            && self
                .saved_controls
                .get(original)
                .is_some_and(|s| s == "appendix")
        {
            self.heading_appendix = Some(original.into());
        }
    }

    pub(super) fn heading_appendix(&self) -> bool {
        self.heading_appendix
            .as_ref()
            .and_then(|name| self.saved_controls.get(name))
            .is_some_and(|target| target == "appendix")
    }

    // Keep the jsarticle heading prefix but omit it from counters only
    // if every relevant section counter has the matching declaration.
    pub(super) fn short_appendix(&self, mut text: &str) -> bool {
        let mut changed = super::BTreeSet::new();
        while let Some(decl) = super::declaration(text.trim_start()) {
            let Some(name) = decl.name.strip_prefix("the") else {
                break;
            };
            if decl.count != 0
                || decl.cmd != "renewcommand"
                || decl.body.split_whitespace().collect::<String>()
                    != format!(r"\Alph{{section}}.\arabic{{{name}}}")
            {
                break;
            }
            changed.insert(name);
            text = decl.tail;
        }
        changed.contains("equation")
            && self
                .declarations
                .values()
                .filter_map(|(_, family)| family.strip_prefix("texsec-"))
                .all(|name| changed.contains(name))
    }

    fn alphabetic(&mut self, name: &str, value: &str) {
        let Some(kind) = name.strip_prefix("the") else {
            return;
        };
        if value.trim() != format!(r"\Alph{{{kind}}}") {
            return;
        }
        let from = format!("texdoc-{kind}");
        for (_, scope) in self.declarations.values_mut() {
            if *scope == from {
                *scope = format!("texalpha-{kind}")
            }
        }
    }
    // A regular shared series uses the owner's name. With aliascnt the
    // auxiliary label uses the alias while the number still uses the owner.
    pub(super) fn counter(&self, kind: &str) -> Option<&str> {
        if let Some(alias) = self.reference_kinds.get(kind) {
            return Some(alias);
        }
        let (_, family) = self.declarations.get(kind)?;
        let (scope, counter) = family.split_once('-')?;
        (scope != "texstar").then_some(counter)
    }

    pub(super) fn has(&self, kind: &str) -> bool {
        self.declarations.contains_key(kind)
    }

    // A preamble can save both halves of an environment under unrelated
    // control names. A later \let copies the saved meanings, not the names.
    pub(super) fn save_control(&mut self, name: &str, target: &str) {
        if name == "appendix" {
            self.heading_appendix = None;
        }
        if !self.has(name) && !name.strip_prefix("end").is_some_and(|s| self.has(s)) {
            self.saved_controls.remove(name);
            if target == "appendix"
                || self.has(target)
                || target.strip_prefix("end").is_some_and(|s| self.has(s))
            {
                self.saved_controls.insert(name.into(), target.into());
            }
        }
    }

    pub(super) fn rewrites(&self, at: usize) -> bool {
        self.blocks.contains_key(&at)
    }

    pub(super) fn apply(
        &self,
        old: &str,
        map: &Value,
        changes: &mut Vec<Change>,
        helper: &mut String,
        styled_theorems: bool,
    ) {
        if let Some((caption, bold)) = &self.proof {
            let name = verbatim::quoted(caption, false);
            let proof = if *bold { "bold_proof" } else { "newproof" };
            helper.push_str(&format!("my proof = {proof} \"{name}\"\n"));
        }
        if self.blocks.is_empty() {
            return;
        }
        let mut declared = BTreeMap::new();
        let mut style_names = BTreeMap::new();
        for item in map["items"].as_array().into_iter().flatten() {
            if item["kind"] != "theorem" {
                continue;
            }
            let Some((name, family)) = item["start"]
                .as_u64()
                .and_then(|at| self.blocks.get(&(at as usize)))
            else {
                continue;
            };
            let Some(start) = item["yu_start"].as_u64().map(|i| i as usize) else {
                continue;
            };
            let Some(tail) = old.get(start..).and_then(|s| s.strip_prefix(r"\theorem")) else {
                continue;
            };
            let (key, tail) = if let Some(t) = tail.strip_prefix(':') {
                let Some((key, rest)) = t.split_once('{') else {
                    continue;
                };
                if !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                    continue;
                }
                (key, rest)
            } else if let Some(t) = tail.strip_prefix('{') {
                ("", t)
            } else {
                continue;
            };
            let rest = tail.strip_prefix('\n').unwrap_or(tail);
            if let Some((kind, title)) = item["start"]
                .as_u64()
                .and_then(|at| self.named.get(&(at as usize)))
            {
                // The TeX reader indexes an alignment, numbered display or
                // complex list in a separate item. Keep its own label and
                // ranges, but close the native theorem after its last item.
                if item["start"]
                    .as_u64()
                    .is_some_and(|at| self.continued.contains(&(at as usize)))
                {
                    if let Some(end) = item["yu_end"]
                        .as_u64()
                        .and_then(|end| old.get(start..end as usize))
                        .map(str::trim_end)
                        .filter(|block| block.ends_with('}'))
                        .map(|block| start + block.len())
                    {
                        // The continued block already has paragraph spacing.
                        // Remove the closing line with its own newline, without
                        // overlapping the replacement of the opening command.
                        let body_start = old.len() - rest.len();
                        let close = if end - 1 > body_start && old[..end].ends_with("\n}") {
                            end - 2
                        } else {
                            end - 1
                        };
                        changes.push(Change {
                            start: close,
                            end,
                            insert: String::new(),
                        });
                    }
                }
                let (scope, series) = family.split_once('-').unwrap_or(("", kind));
                let within = match scope {
                    "texsec" => "section",
                    "texchap" => "chapter",
                    "texstar" => "unnumbered",
                    "texalpha" => "Alph",
                    _ => "document",
                };
                let step = item["start"]
                    .as_u64()
                    .and_then(|at| self.steps.get(&(at as usize)));
                let inline = step
                    .filter(|head| {
                        item["yu_end"].as_u64().is_some_and(|end| {
                            head.inline(old, old.len() - rest.len(), end as usize, changes)
                        })
                    })
                    .map(|head| head.options(within));
                let count = declared.len() + 1;
                let definition = (kind, name, family, inline.clone());
                let command = declared.entry(definition).or_insert_with(|| {
                    // A TeX environment may share a name with a Yulang
                    // keyword, a standard command or a math definition.
                    let regular = matches!(
                        kind.as_str(),
                        "theorem"
                            | "lemma"
                            | "definition"
                            | "proposition"
                            | "corollary"
                            | "remark"
                            | "example"
                            | "exercise"
                            | "thm"
                            | "lem"
                            | "prop"
                            | "defn"
                            | "cor"
                            | "rem"
                            | "claim"
                            | "conjecture"
                            | "axiom"
                            | "problem"
                            | "observation"
                            | "assumption"
                            | "fact"
                            | "notation"
                            | "question"
                            | "result"
                            | "property"
                            | "principle"
                    );
                    let cmd = if let Some(head) = step {
                        let base = match head.command.as_str() {
                            name @ ("proofstep" | "nextstep" | "stage" | "nextphase") => name,
                            _ => "step",
                        };
                        if old.contains(&format!("my {base} "))
                            || helper.contains(&format!("my {base} "))
                        {
                            format!("{base}{count}")
                        } else {
                            base.to_owned()
                        }
                    } else if regular && !old.contains(&format!("my {kind} ")) {
                        kind.clone()
                    } else {
                        format!("statement{count}")
                    };
                    if let Some(options) = &inline {
                        helper.push_str(&format!(
                            "my {cmd} = step_heading({options}\"{}\", \"{series}\")\n",
                            verbatim::quoted(name, false)
                        ));
                        return cmd;
                    }
                    let style = self.styles.get(kind).filter(|_| styled_theorems);
                    let (constructor, style) = if step.is_some() {
                        ("newstep".to_owned(), String::new())
                    } else if let Some(design) = style.and_then(|name| self.designs.get(name)) {
                        (
                            design.constructor(&mut style_names, old, helper),
                            String::new(),
                        )
                    } else {
                        (
                            "newtheorem".to_owned(),
                            style.map_or_else(String::new, |s| format!("style=\"{s}\", ")),
                        )
                    };
                    let alias = self.reference_kinds.get(kind)
                        .map_or_else(String::new, |alias| format!("alias=\"{alias}\", "));
                    helper.push_str(&format!(
                        "my {cmd} = {constructor}({style}{alias}\"{}\", \"{series}\", \"{within}\")\n",
                        verbatim::quoted(name, false)
                    ));
                    cmd
                });
                let mut opts = vec![];
                if !key.is_empty() {
                    opts.push(format!("ref=\"{key}\""));
                }
                if let Some(name) = title {
                    opts.push(format!("title=\"{}\"", verbatim::quoted(name, false)));
                }
                let args = if inline.is_some() {
                    if key.is_empty() {
                        r#"("")"#.to_owned()
                    } else {
                        format!(":{key}")
                    }
                } else if opts.is_empty() {
                    String::new()
                } else {
                    format!("({})", opts.join(", "))
                };
                changes.push(Change {
                    start,
                    end: old.len() - rest.len(),
                    insert: format!(
                        "\\{command}{args}{}",
                        if inline.is_some() { "[" } else { "{" }
                    ),
                });
                continue;
            }
            let variant = item["start"]
                .as_u64()
                .and_then(|at| self.variants.get(&(at as usize)))
                .copied();
            if let Some(caption @ ("figcaption" | "tablecaption" | "longcaption" | "codecaption")) =
                variant
            {
                let caption = if caption == "codecaption" {
                    name.as_str()
                } else {
                    caption
                };
                let mut opts = vec![];
                if !key.is_empty() {
                    opts.push(format!(r#"ref="{key}""#));
                }
                if family.starts_with("texchap-") {
                    opts.push("chapter=true".into());
                }
                if name.starts_with("Fig.") || name.starts_with("Table") {
                    opts.push("english=true".into());
                }
                let args = if opts.is_empty() {
                    String::new()
                } else {
                    format!("({})", opts.join(", "))
                };
                changes.push(Change {
                    start,
                    end: old.len() - rest.len(),
                    insert: format!("\\{caption}{args}{{"),
                });
                continue;
            }
            let sep = if family.starts_with("texstar-") || variant.is_some() {
                ""
            } else {
                " "
            };
            let command = variant.unwrap_or("assertion");
            changes.push(Change {
                start,
                end: old.len() - rest.len(),
                insert: format!(r#"\{command}("{family}","{name}{sep}","{key}"){{"#),
            });
        }
    }
}

impl Document {
    // Figures, tables and user-defined counted callouts use the same
    // live numbering pass as theorems, but keep their own native styles.
    pub(super) fn step_head(
        &mut self,
        counter: &str,
        title: &str,
        family: &str,
        key: &str,
        heading: StepHeading,
    ) {
        self.paragraph();
        self.statements.steps.insert(self.text.len(), heading);
        self.statements
            .named
            .insert(self.text.len(), (format!("step-{counter}"), None));
        self.numbered_head("step", title, &format!("{family}-{counter}"), key);
    }

    pub(super) fn numbered_head(
        &mut self,
        variant: &'static str,
        name: &str,
        family: &str,
        key: &str,
    ) {
        self.paragraph();
        let at = self.text.len();
        self.statements.variants.insert(at, variant);
        self.statements
            .blocks
            .insert(at, (name.to_owned(), family.to_owned()));
        self.text.push_str(r"\begin{theorem}");
        if !key.is_empty() {
            self.text.push_str(&format!("\\label{{{key}}}"));
        }
    }

    pub(super) fn caption<'a>(
        &mut self,
        caption: &str,
        tail: &'a str,
        depth: usize,
        long: bool,
    ) -> Result<&'a str> {
        // article.cls supplies its own labels in both article templates.
        // The local English override selects the abbreviated jsclasses form.
        let english = self
            .layout
            .js
            .as_ref()
            .is_some_and(|js| js.english && !js.xe);
        // A chapter loaded with \input may contain all the floats. Decide
        // here so starred captions, listings and examples in code blocks
        // do not change the document's numbered caption style.
        if !long && self.caption_package == Some(super::jsclasses::CaptionStyle::Colon) {
            if let Some(js) = self.layout.js.as_mut() {
                js.colon_captions();
            }
        }
        let (kind, name) = if long || self.caption_env == Some(true) {
            ("table", if english { "Table " } else { "表" })
        } else {
            ("figure", if english { "Fig. " } else { "図" })
        };
        let within = if self.chapters { "texchap" } else { "texdoc" };
        let (key, inner, rest) =
            super::floats::split(caption, tail).unwrap_or_else(|| ("", caption.to_owned(), tail));
        let variant = if long && self.layout.js.is_some() {
            "longcaption"
        } else if kind == "table" {
            "tablecaption"
        } else {
            "figcaption"
        };
        let name = if self.layout.js.is_none() { "" } else { name };
        self.numbered_head(variant, name, &format!("{within}-{kind}"), key);
        self.render(inner.trim(), depth + 1)?;
        self.text.push_str(r"\end{theorem}");
        self.paragraph();
        Ok(rest)
    }

    pub(super) fn js_qed_line(&mut self) {
        if let Some(js) = &self.layout.js {
            let stroke = js.space("0.4pt").unwrap_or(399);
            self.paragraph();
            self.emit(format!(r#"\flow("qed-line {stroke}")"#));
            self.paragraph();
        }
    }

    // In amsthm, entering horizontal mode consumes the pending heading.
    // Keep this distinction only at a heading followed by a list.
    pub(super) fn heading_body<'a>(&mut self, body: &'a str) -> &'a str {
        if let Some(list) = separated_list(body) {
            self.emit(r"\heading_break()");
            return list;
        }
        body
    }

    // In amsthm the outermost level of a proof heading is normal-weight
    // italic. Only at this level is \textup equivalent to \textnormal.
    // Nested bold and sans groups own their own choice of family.
    pub(super) fn render_proof_heading(&mut self, title: &str, depth: usize) -> Result<()> {
        let saved = self.statements.proof_heading_depth.replace(depth);
        let result = self.render_title(title, depth);
        self.statements.proof_heading_depth = saved;
        result
    }

    // amsthm opens a trivlist. Its heading and the QED box both belong
    // to the running text, including when a proof starts on a new line.
    pub(super) fn js_proof(&mut self, body: &str, depth: usize, manual: bool) -> Result<()> {
        let js = self.layout.js.as_ref().unwrap();
        let name = js.proof_name.as_deref().unwrap_or("Proof");
        let (heading, body) = option(body).unwrap_or((name, body));
        let heading = heading.trim().to_owned();
        // A blank line before \end{proof} ends horizontal mode. In
        // amsthm this gives the QED mark a paragraph of its own.
        let separate = body
            .trim_end_matches([' ', '\t', '\r'])
            .strip_suffix('\n')
            .is_some_and(|s| s.trim_end_matches([' ', '\t', '\r']).ends_with('\n'))
            || body.trim_end().ends_with(r"\par");
        let body = body.trim();
        let default = &self
            .statements
            .proof
            .get_or_insert_with(|| (name.to_owned(), js.proof_bold))
            .0;
        let plain = proof_title(&heading).filter(|_| !(js.ptex && heading.contains('–')));
        let rich = plain.is_none();
        let mut opts = vec![];
        if let Some((title, upright)) = plain {
            if &title != default || upright {
                opts.push(format!("title=\"{}\"", verbatim::quoted(&title, false)));
            }
            if upright {
                opts.push("upright=true".into());
            }
        }
        if manual {
            opts.push("mark=false".into());
        } else if separate {
            opts.push("separate=true".into());
        }
        let args = if opts.is_empty() {
            String::new()
        } else {
            format!("({})", opts.join(", "))
        };
        self.paragraph();
        self.emit(format!("\\proof{args}{{"));
        if rich {
            self.emit(r"\proof_title[");
            self.render_proof_heading(&heading, depth + 1)?;
            if !heading.ends_with(['.', '!', '?']) {
                self.emit(r#"\chars(".")"#);
            }
            self.emit("]");
        }
        let leading = body
            .strip_prefix(r"\begin")
            .and_then(group)
            .filter(|(kind, _)| matches!(*kind, "enumerate" | "itemize"))
            .filter(|(kind, tail)| super::lists::Sequence::read(self, kind, tail).is_none())
            .and_then(|(kind, tail)| super::lists::Items::read(self, kind, tail));
        if let Some((mut list, rest)) = leading {
            list.lead(self, depth, true)?;
            self.paragraph();
            list.write(self, depth, 1)?;
            self.render(rest.trim(), depth + 1)?;
        } else {
            let body = self.heading_body(body);
            self.render(body, depth + 1)?;
        }
        self.paragraph();
        self.emit("}");
        self.paragraph();
        Ok(())
    }

    // Card writers temporarily typeset a proposition as an example.
    // Accept only a complete pair of literal assignments, with declared
    // environments at both ends. Leave all other macro bodies untouched.
    pub(super) fn switch_statement(&mut self, body: &str) -> bool {
        fn assignment(s: &str) -> Option<(&str, &str, &str)> {
            let ("let", tail) = super::command(s.trim_start())? else {
                return None;
            };
            let (name, tail) = super::command(tail.trim_start())?;
            let tail = tail.trim_start();
            let (value, tail) =
                super::command(tail.strip_prefix('=').unwrap_or(tail).trim_start())?;
            Some((name, value, tail))
        }
        let Some((name, begin, rest)) = assignment(body) else {
            return false;
        };
        let Some((end_name, end, rest)) = assignment(rest) else {
            return false;
        };
        if !rest.trim().is_empty()
            || !self.statements.has(name)
            || end_name.strip_prefix("end") != Some(name)
        {
            return false;
        }
        let saved = &self.statements.saved_controls;
        let target = saved.get(begin).map_or(begin, String::as_str);
        let closing = saved.get(end).map_or(end, String::as_str);
        if !self.statements.has(target)
            || closing.strip_prefix("end") != Some(target)
            || saved.contains_key(begin) != saved.contains_key(end)
        {
            return false;
        }
        let target = if saved.contains_key(begin) {
            target.to_owned()
        } else {
            self.theorem_switches
                .get(target)
                .cloned()
                .unwrap_or_else(|| target.to_owned())
        };
        self.record_binding(name);
        if name == target {
            self.theorem_switches.remove(name);
        } else {
            self.theorem_switches.insert(name.to_owned(), target);
        }
        true
    }

    pub(super) fn statement<'a>(
        &mut self,
        kind: &str,
        tail: &'a str,
        depth: usize,
    ) -> Result<Option<&'a str>> {
        let Some((body, after)) = tail.split_once(&format!("\\end{{{kind}}}")) else {
            return Ok(None);
        };
        if body.contains(&format!("\\begin{{{kind}}}")) {
            return Ok(None);
        }
        let (title, body) = option(body).unwrap_or(("", body));
        let (key, body) = body
            .trim_start()
            .strip_prefix(r"\label")
            .and_then(group)
            .unwrap_or(("", body));
        // Some authors put the label at the end of the optional
        // theorem heading. Do not leave it inside an inline title.
        let (title, key) = title
            .rsplit_once(r"\label")
            .and_then(|(head, t)| {
                group(t)
                    .filter(|(_, r)| key.is_empty() && r.trim().is_empty())
                    .map(|(label, _)| (head.trim_end(), label.trim()))
            })
            .unwrap_or((title, key));
        // A label before a nested list can follow the statement prose.
        // Transfer only a single top-level label at that boundary.
        let moved = body
            .split_once(r"\label")
            .filter(|(head, _)| {
                key.is_empty()
                    && !head.contains(r"\begin")
                    && (!head.contains(r"\[") || self.difference)
            })
            .and_then(|(head, rest)| {
                let (name, after) = group(rest)?;
                if name.contains(['{', '}', '\\', '%'])
                    || name.is_empty()
                    || !(after.trim().is_empty()
                        || (self.difference
                            && (head.trim_start().starts_with(r"\textcolor{red}")
                                || head.trim_start().starts_with(r"\textcolor[RGB]"))
                            && after.trim_start().starts_with(r"\textcolor{blue}"))
                        || [r"\begin{enumerate}", r"\begin{itemize}"]
                            .iter()
                            .any(|s| after.trim_start().starts_with(s)))
                {
                    return None;
                }
                Some((name.trim(), format!("{head}{after}")))
            });
        let (key, body) = moved
            .as_ref()
            .map_or((key, body), |(name, body)| (*name, body.as_str()));
        let body = self.crossrefs.after_aliases(key, body);
        self.paragraph();
        let start = self.text.len();
        // Match the original \end first. The copied meaning supplies
        // the visible title, counter family and theorem style together.
        let kind = self.theorem_switches.get(kind).map_or(kind, String::as_str);
        self.statements
            .blocks
            .insert(self.text.len(), self.statements.declarations[kind].clone());
        let simple = jsclasses::heading(title).filter(|_| {
            !self.layout.js.as_ref().is_some_and(|j| j.xe)
                && !(self.layout.ptex() && title.contains('–'))
        });
        self.statements
            .named
            .insert(self.text.len(), (kind.to_owned(), simple.clone()));
        self.text.push_str(r"\begin{theorem}");
        if !key.is_empty() {
            self.text.push_str(&format!("\\label{{{key}}}"));
        }
        if !title.trim().is_empty() && simple.is_none() {
            self.emit(r"\theorem_note[");
            self.render_title(title, depth + 1)?;
            self.emit("]");
        }
        // A numbered display has a separate anchor. Preserve its number
        // and link even when it is the first element of the proof.
        let body = body.trim();
        let leading = body
            .strip_prefix(r"\begin")
            .and_then(group)
            .filter(|(kind, _)| matches!(*kind, "enumerate" | "itemize"))
            .filter(|(kind, tail)| super::lists::Sequence::read(self, kind, tail).is_none())
            .and_then(|(kind, tail)| super::lists::Items::read(self, kind, tail));
        if let Some((mut list, rest)) = leading {
            self.emit(r"\glue(200)");
            list.lead(self, depth, false)?;
            self.text.push_str(r"\end{theorem}");
            self.paragraph();
            list.write(self, depth, 1)?;
            self.render(rest.trim(), depth + 1)?;
            self.paragraph();
            return Ok(Some(after));
        }
        let body = self.heading_body(body);
        // The heading reader folds its contents into one inline run.
        // Keep every paragraph of a leading stretch group in the body,
        // including the first one that shares the theorem heading.
        let cut = if body.starts_with('{')
            && group(body).is_some_and(|(inner, _)| self.local_stretch(inner, "").is_some())
        {
            0
        } else {
            statement_end(body, &self.statements)
        };
        self.render(&body[..cut], depth + 1)?;
        self.text.push_str(r"\end{theorem}");
        self.paragraph();
        if cut < body.len() {
            self.statements.continued.insert(start);
            // The heading and its numbered display are rendered in
            // separate calls. A trailing group can end the paragraph
            // before the display, even with no intervening blank line.
            if self.layout.ams.is_some()
                && body[..cut]
                    .trim_end()
                    .strip_suffix('}')
                    .is_some_and(|inner| super::after_paragraph(inner))
                && super::math(&body[cut..])
                    .is_some_and(|(left, _, _, _)| !matches!(left, "$" | r"\(" | r"\begin{math}"))
            {
                self.display_paragraph();
            }
            self.render(&body[cut..], depth + 1)?;
            self.paragraph();
            self.emit("}");
            self.paragraph();
        }
        Ok(Some(after))
    }
}

#[test]
fn statement_counters_follow_the_series_used_in_the_body() -> Result<()> {
    let source = r"\documentclass{jsarticle}
\newtheorem{itemno}{項目}
\newtheorem{claim}[itemno]{主張}
\newtheorem{other}{別項}
\renewcommand{\theitemno}{Ex\arabic{itemno}}
\renewcommand{\theother}{B\arabic{other}}
\counterwithin {equation} {itemno}
\begin{document}
\begin{claim}結論。\end{claim}
\begin{equation}x=y\end{equation}
\end{document}";
    let settings = |source: &str| -> Result<_> {
        let doc = Document::parse(source, false)?;
        let writer = doc.layout.js.unwrap().writer(&Value::Null);
        Ok((writer, doc.statements.prefix_settings().collect::<Vec<_>>()))
    };
    for class in ["jsarticle", "jsbook", "jsreport"] {
        let (writer, commands) = settings(&source.replace("jsarticle", class))?;
        assert!(writer.contains(r#"equations="itemno""#), "{writer}");
        assert_eq!(commands, [r#"\counter_prefix("itemno", "Ex")"#]);
    }
    for unsupported in [
        r"Ex\arabic{claim}",
        r"\prefix\arabic{itemno}",
        r"Ex\arabic{itemno}!",
        r#"E"x\arabic{itemno}"#,
    ] {
        let (_, names) = settings(&source.replace(r"Ex\arabic{itemno}", unsupported))?;
        assert!(names.is_empty());
    }
    for other in [
        source.replace("jsarticle", "article"),
        source.replace("jsarticle", "ltjsarticle"),
        source.replace("jsarticle", "bxjsarticle"),
        source.replace(r"\counterwithin", r"% \counterwithin"),
        source.replace("{equation} {itemno}", "{equation} {other}"),
        source.replace("{equation} {itemno}", "{equation} {claim}"),
        source.replace(
            r"\begin{document}",
            r"\renewcommand{\theequation}{\arabic{equation}}\begin{document}",
        ),
        source.replace(
            r"\begin{document}",
            r"\counterwithout{equation}{itemno}\begin{document}",
        ),
    ] {
        let (writer, _) = settings(&other)?;
        assert!(!writer.contains("equations="), "{writer}");
    }
    Ok(())
}

#[test]
fn aliases_share_a_number_series_and_keep_their_reference_names() {
    let mut s = Statements::default();
    s.declare("thm", "Theorem", None, Some("section"), false);
    s.declare("note", "Note", None, None, true);
    s.alias("lemma", "thm");
    s.alias("method", "lemma");
    s.alias("thm", "method");
    s.alias("lemma", "note");
    s.alias("bad", "note");
    s.alias("self", "self");
    s.alias(r#"x", y="a"#, "thm");
    s.declare("lemma", "Lemma", Some("lemma"), None, false);
    s.declare("prop", "Proposition", Some("thm"), None, false);
    s.declare("ex", "Example", Some("method"), None, false);
    assert_eq!(s.aliases.len(), 2);
    assert_eq!(s.counter("lemma"), Some("lemma"));
    assert_eq!(s.counter("ex"), Some("method"));
    assert_eq!(s.counter("prop"), Some("thm"));
    for kind in ["lemma", "ex", "prop", "thm"] {
        assert_eq!(s.declarations[kind].1, "texsec-thm");
    }
}

#[test]
fn theorem_switches_reject_unpaired_or_visible_assignments() {
    let mut doc = Document::default();
    doc.statements
        .declare("proposition", "Proposition", None, None, false);
    doc.statements
        .declare("example", "Example", None, None, false);
    for invalid in [
        r"\let\proposition\example",
        r"\let\proposition\example\let\endproposition\endproposition",
        r"\let\proposition\example\let\endproposition\endexample Visible",
        r"\let\proposition\undefined\let\endproposition\endundefined",
    ] {
        assert!(!doc.switch_statement(invalid));
        assert!(doc.theorem_switches.is_empty());
    }
}

fn separated_list(body: &str) -> Option<&str> {
    fn skip(mut s: &str) -> Option<&str> {
        while s.trim_start().starts_with('%') {
            s = super::opaque(s.trim_start())?;
        }
        Some(s.trim_start())
    }
    let ("leavevmode", tail) = super::command(skip(body)?)? else {
        return None;
    };
    let list = skip(tail)?;
    let ("begin", tail) = super::command(list)? else {
        return None;
    };
    let (kind, _) = group(tail)?;
    matches!(kind, "enumerate" | "itemize" | "description").then_some(list)
}

// Close the heading only at a complete block boundary. In particular,
// \begin{aligned} inside \[ ... \] must never split its enclosing formula.
fn statement_end(body: &str, declarations: &Statements) -> usize {
    let mut rest = body;
    while !rest.is_empty() {
        // The first paragraph is read as an inline theorem heading.
        // A blank line or \par starts a real paragraph in its body.
        if rest
            .strip_prefix('\n')
            .is_some_and(|s| s.trim_start_matches([' ', '\r', '\t']).starts_with('\n'))
        {
            return body.len() - rest.len();
        }
        if let Some(t) = super::opaque(rest) {
            rest = t;
            continue;
        }
        if rest.starts_with('{') {
            if let Some((_, tail)) = group(rest) {
                rest = tail;
                continue;
            }
        }
        if let Some((l, inside, _, t)) = super::math(rest) {
            if matches!(
                l,
                r"\begin{equation}"
                    | r"\begin{align}"
                    | r"\begin{align*}"
                    | r"\begin{alignat}"
                    | r"\begin{alignat*}"
                    | r"\begin{gather}"
                    | r"\begin{gather*}"
                    | r"\begin{multline}"
                    | r"\begin{multline*}"
                    | r"\begin{eqnarray}"
                    | r"\begin{eqnarray*}"
            ) || super::numbering::tag(inside).is_some()
                || inside.contains(r"\label{")
            {
                return body.len() - rest.len();
            }
            rest = t;
        } else if let Some((cmd, t)) = super::command(rest) {
            if cmd == "par"
                || cmd == "begin"
                    && group(t).is_some_and(|(kind, _)| {
                        declarations.has(kind)
                            || matches!(
                                kind,
                                "proof"
                                    | "enumerate"
                                    | "itemize"
                                    | "description"
                                    | "tabular"
                                    | "longtable"
                            )
                    })
            {
                return body.len() - rest.len();
            }
            rest = t;
        } else {
            rest = &rest[rest.chars().next().unwrap().len_utf8()..];
        }
    }
    body.len()
}
