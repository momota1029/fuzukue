//! Read the small declarative part of an author's class extensions. No TeX
//! execution, disk access, catcode changes, or delimited argument matching.
use super::*;

#[derive(Default)]
pub(super) struct Definitions {
    environments: BTreeMap<String, Environment>,
    pub(super) columns: BTreeMap<char, (usize, String)>,
    counters: BTreeMap<String, (usize, String)>,
    section: i64,
}

impl Definitions {
    pub(super) fn opening(&self, name: &str) -> Option<&str> {
        let env = self.environments.get(name)?;
        (env.arity == 0).then_some(env.open.as_str())
    }

    pub(super) fn wraps_panel(&self, name: &str) -> bool {
        self.environments.get(name).is_some_and(|env| {
            env.arity == 0
                && env.open.trim_start().starts_with(r"\begin{tbox}")
                && env.close.trim() == r"\end{tbox}"
        })
    }

    pub(super) fn minipage(&self, name: &str) -> Option<&str> {
        let env = self.environments.get(name)?;
        if env.arity != 0 || env.close.trim() != r"\end{minipage}" {
            return None;
        }
        env.open.trim().strip_prefix(r"\begin{minipage}")
    }
}

#[derive(Clone)]
struct Environment {
    arity: usize,
    default: Option<String>,
    open: String,
    close: String,
}

pub(super) fn substitute(template: &str, args: &[&str]) -> Option<String> {
    // A literal \# in a URL is one control symbol. Inspect the template,
    // never the substituted argument, for a preceding backslash.
    let mut out = String::new();
    let mut from = 0;
    for (at, _) in template.match_indices('#') {
        if template[..at]
            .bytes()
            .rev()
            .take_while(|&b| b == b'\\')
            .count()
            % 2
            == 1
        {
            continue;
        }
        let part = &template[at + 1..];
        out.push_str(&template[from..at]);
        let k = part.as_bytes().first()?.checked_sub(b'1')? as usize;
        let arg = args.get(k)?;
        if out.len() + arg.len() > 256 * 1024 {
            return None;
        }
        let word = |tail: &str| tail.starts_with(|c: char| c.is_ascii_alphabetic());
        if word(arg) && formula::ends_word(&out) {
            out.push(' ');
        }
        out.push_str(arg);
        if word(&part[1..]) && formula::ends_word(&out) {
            out.push(' ');
        }
        from = at + 2;
    }
    out.push_str(&template[from..]);
    (out.len() <= 256 * 1024).then_some(out)
}

#[test]
fn only_substitute_unescaped_macro_parameters() {
    assert_eq!(
        substitute(
            r"\href{https://example.org/a.pdf\#page=#1}{#2}",
            &["4", "p. 4"]
        )
        .as_deref(),
        Some(r"\href{https://example.org/a.pdf\#page=4}{p. 4}")
    );
    assert_eq!(
        substitute(r"#1\\#2", &["a#", r"\#"]).as_deref(),
        Some(r"a#\\\#")
    );
    // Adjacent argument tokens are still distinct in the text branches
    // of bilingual author commands and in inline mathematics.
    assert_eq!(
        substitute(r"\ifjp#2\else#1\fi", &["First", "Second"]).as_deref(),
        Some(r"\ifjp Second\else First\fi")
    );
    assert_eq!(
        substitute(r"#1abc", &[r"\alpha"]).as_deref(),
        Some(r"\alpha abc")
    );
    assert_eq!(
        substitute("pre#1suffix", &["fix"]).as_deref(),
        Some("prefixsuffix")
    );
    assert!(substitute("#3", &["one", "two"]).is_none());
}

pub(super) fn parts<'a>(s: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
    scan(s, name, |_| {})
}

// The LaTeX writer scopes a painted display or statement with
// \begingroup. Match just that structure. Other groups may change
// definitions or paragraph settings and still need the normal scanner.
pub(super) fn color_group<'a>(s: &'a str, preamble: &str) -> Option<(&'a str, &'a str)> {
    let ("begingroup", inside) = command(s)? else {
        return None;
    };
    let mut rest = inside.trim_start();
    if let Some((_, tail)) = command(rest).filter(|(cmd, _)| font(cmd).is_some()) {
        rest = tail.trim_start();
    }
    let ("color", args) = command(rest)? else {
        return None;
    };
    let (Some(_), tail) = theme::color_argument(preamble, args)? else {
        return None;
    };
    let ("begin", name) = command(tail.trim_start())? else {
        return None;
    };
    let (kind, body) = group(name)?;
    let (_, after) = parts(body, kind)?;
    let ("endgroup", next) = command(after.trim_start())? else {
        return None;
    };
    Some((
        &inside[..inside.len() - after.len()],
        jsclasses::after_control_word(next),
    ))
}

// An inner proof owns its own QED. It must neither close the enclosing
// proof nor suppress the mark that belongs to the enclosing proof.
pub(super) fn proof_parts(s: &str) -> Option<(&str, &str, bool)> {
    let mut manual = false;
    let (body, tail) = scan(s, "proof", |cmd| manual |= cmd == "qedhere")?;
    Some((body, tail, manual))
}

// Consume the matching \end, skipping literal examples and nested instances.
fn scan<'a>(mut s: &'a str, name: &str, mut outer: impl FnMut(&str)) -> Option<(&'a str, &'a str)> {
    let start = s;
    let mut nested = 0usize;
    while !s.is_empty() {
        if let Some(t) = opaque(s) {
            s = t;
            continue;
        }
        if let Some((cmd, t)) = command(s) {
            if matches!(cmd, "begin" | "end") {
                if let Some((_, tail)) = group(t).filter(|x| x.0 == name) {
                    if cmd == "begin" {
                        nested += 1;
                    } else if nested == 0 {
                        return Some((&start[..start.len() - s.len()], tail));
                    } else {
                        nested -= 1;
                    }
                    s = tail;
                    continue;
                }
            }
            if nested == 0 {
                outer(cmd);
            }
            s = t;
        } else {
            s = &s[s.chars().next()?.len_utf8()..];
        }
    }
    None
}

#[test]
fn nested_proof_marks_belong_to_their_own_environment() {
    let input = r"Start. % \qedhere\end{proof}
\verb|\qedhere|
\begin{proof}[Part]
  \[a=b.\qedhere\]
\end{proof}
Finish.\end{proof} Next.";
    let (body, tail, manual) = proof_parts(input).unwrap();
    assert!(body.ends_with("Finish.") && body.contains(r"\end{proof}"));
    assert_eq!(tail, " Next.");
    assert!(!manual);
    let inner = body.split_once(r"\begin{proof}").unwrap().1;
    assert!(proof_parts(inner).unwrap().2);
    assert!(proof_parts(r"\begin{proof}x\end{proof}").is_none());
}

// Replacement text has already had its comments removed. Look inside
// groups, but keep control words and control symbols (including \\) whole.
pub(super) fn replacement_commands(mut body: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        let (name, rest) = command(&body[body.find('\\')?..])?;
        body = rest;
        Some(name)
    })
}

#[test]
fn replacement_commands_distinguish_prefixes_and_escaped_backslashes() {
    let body = strip_comments(
        r"\widehatExtra{\\widetilde}% \widehat
{\widetilde{#1}}\w x",
    );
    assert_eq!(
        replacement_commands(&body).collect::<Vec<_>>(),
        [r"widehatExtra", r"\", "widetilde", "w"]
    );
}

impl Document {
    pub(super) fn register<'s>(&mut self, cmd: &str, t: &'s str) -> Option<&'s str> {
        match cmd {
            "expandafter" => self.named_constant(t),
            "long" => {
                let (op, s) = command(t.trim_start())?;
                if matches!(op, "def" | "gdef") {
                    self.register(op, s)
                } else {
                    None
                }
            }
            "def" | "gdef" => {
                let (key, mut rest) = command(t.trim_start())?;
                if !key.bytes().all(|c| c.is_ascii_alphabetic() || c == b'@') {
                    return None;
                }
                let mut count = 0;
                rest = rest.trim_start();
                while count < 9 && rest.starts_with(&format!("#{}", count + 1)) {
                    count += 1;
                    rest = &rest[2..];
                }
                let (body, tail) = group(rest)?;
                if cmd == "gdef" {
                    for scope in &mut self.scopes {
                        scope.remove(key);
                    }
                } else {
                    self.record_binding(key);
                }
                self.named_values.remove(key);
                self.aliases.remove(key);
                self.defaults.remove(key);
                // Unlike a unary \newcommand, a primitive definition has
                // no corresponding function in the generated manuscript.
                let body = strip_comments(body);
                if count == 1
                    && replacement_commands(&body)
                        .any(|name| matches!(name, "widehat" | "widetilde"))
                {
                    self.inline_definitions.insert(key.into());
                }
                self.macros.insert(key.into(), (count, body));
                Some(tail)
            }
            "newif" => {
                let (name, tail) = command(t.trim_start())?;
                let flag = name.strip_prefix("if").filter(|f| !f.is_empty())?;
                self.switches.insert(flag.into(), false);
                Some(tail)
            }
            "newenvironment" | "renewenvironment" | "provideenvironment" | "newcolumntype"
            | "newtcolorbox" | "renewtcolorbox" => {
                let (key, t) = group(t.trim_start_matches('*'))?;
                let (n, t) = option(t).unwrap_or(("0", t));
                let arity: usize = n.trim().parse().ok()?;
                if arity > 9 || key.is_empty() {
                    return None;
                }
                if cmd == "newcolumntype" {
                    let (body, tail) = group(t)?;
                    if key.chars().count() == 1 {
                        self.extensions
                            .columns
                            .insert(key.chars().next()?, (arity, body.into()));
                    }
                    return Some(tail);
                }
                let (default, t) = option(t).map_or((None, t), |(s, t)| (Some(s.to_owned()), t));
                let (open, t) = group(t)?;
                let (open, close, t) = if matches!(cmd, "newtcolorbox" | "renewtcolorbox") {
                    if key == "tcolorbox" || (arity == 0 && default.is_some()) {
                        return None;
                    }
                    (
                        format!(r"\begin{{tcolorbox}}[{}]", strip_comments(open)),
                        r"\end{tcolorbox}".into(),
                        t,
                    )
                } else {
                    let (close, t) = group(t)?;
                    (strip_comments(open), strip_comments(close), t)
                };
                if !key.contains('\\')
                    && (cmd != "provideenvironment"
                        || !self.extensions.environments.contains_key(key))
                {
                    self.extensions.environments.insert(
                        key.into(),
                        Environment {
                            arity,
                            default,
                            open,
                            close,
                        },
                    );
                }
                Some(t)
            }
            "newcounter" => {
                let (name, t) = group(t)?;
                let (parent, t) = option(t).unwrap_or(("", t));
                self.extensions
                    .counters
                    .insert(name.into(), (0, parent.into()));
                Some(t)
            }
            _ => {
                let flag = cmd
                    .strip_suffix("true")
                    .or_else(|| cmd.strip_suffix("false"))?;
                *self.switches.get_mut(flag)? = cmd.ends_with("true");
                Some(t)
            }
        }
    }

    // Only select literal branches in the preamble. Leave package-dependent
    // tests alone when their contents cannot be read as declarations.
    pub(super) fn flags<'s>(&mut self, cmd: &str, t: &'s str) -> Option<&'s str> {
        let (take, t) = if cmd == "ifdefined" {
            let (name, t) = command(t.trim_start())?;
            (
                self.macros.contains_key(name)
                    || name
                        .strip_prefix("if")
                        .is_some_and(|k| self.switches.contains_key(k)),
                t,
            )
        } else {
            (*self.switches.get(cmd.strip_prefix("if")?)?, t)
        };
        let (yes, no, end) = branch(t, &self.switches)?;
        let mut rest = if take { yes } else { no };
        let mut changes = Vec::new();
        while !rest.trim_start().is_empty() {
            rest = rest.trim_start();
            if let Some(s) = opaque(rest) {
                rest = s;
                continue;
            }
            let (name, t) = command(rest)?;
            let key = name
                .strip_suffix("true")
                .or_else(|| name.strip_suffix("false"))?;
            if !self.switches.contains_key(key) {
                return None;
            }
            changes.push((key, name.ends_with("true")));
            rest = t;
        }
        for (name, value) in changes {
            self.switches.insert(name.into(), value);
        }
        Some(end)
    }

    pub(super) fn defined_environment<'s>(
        &mut self,
        name: &str,
        s: &'s str,
        depth: usize,
    ) -> Result<Option<&'s str>> {
        let Some(def) = self.extensions.environments.get(name).cloned() else {
            return Ok(None);
        };
        if name == "tbox"
            && def.arity == 2
            && def.default.is_some()
            && def.open.starts_with(r"\begin{tcolorbox}[")
            && def.open.contains("title={#2}")
            && (def.open.contains("colback=tspanel") || def.open.contains("colback=fpanel"))
        {
            if let Some(tail) = self.talk_box(s, depth)? {
                return Ok(Some(tail));
            }
        }
        let mut args = vec![];
        let mut t = s;
        for i in 0..def.arity {
            if let Some(default) = def.default.as_deref().filter(|_| i == 0) {
                let (value, tail) = option(t).unwrap_or((default, t));
                args.push(value);
                t = tail;
            } else if let Some((value, tail)) = arg(t) {
                args.push(value);
                t = tail;
            } else {
                return Ok(None);
            }
        }
        let Some((body, tail)) = parts(t, name) else {
            return Ok(None);
        };
        let Some(open) = substitute(&def.open, &args) else {
            return Ok(None);
        };
        let prior = self.body_face;
        if let Some(CountedHead {
            counter,
            title,
            suffix,
            pre,
            post,
            after,
            key,
            content,
        }) = counted_head(&open, body)
        {
            let within = self
                .extensions
                .counters
                .get(counter)
                .map(|(_, parent)| parent.as_str());
            let family = match within {
                Some("section") => Some("texsec"),
                Some("chapter") => Some("texchap"),
                Some("") => Some("texdoc"),
                _ => None,
            };
            if let Some(family) = family {
                self.render(pre, depth + 1)?;
                if post.trim_start().starts_with(r"\small") {
                    self.set_body_face((9, prior.1));
                }
                // A bold, numbered paragraph has no theorem punctuation
                // or surrounding list glue. Keep the counter live while
                // using the author's own leading and trailing skips.
                if self.layout.js.is_some() && after.contains(r"\par") && !suffix.trim().is_empty()
                {
                    self.step_head(
                        counter,
                        &title,
                        family,
                        key,
                        statements::StepHeading {
                            command: name.to_owned(),
                            ink: None,
                            gap: false,
                            run_in: false,
                        },
                    );
                    self.render(suffix, depth + 1)?;
                } else {
                    self.numbered_head("assertion", &title, &format!("{family}-{counter}"), key);
                    self.emit(r"\strong[");
                    self.render(suffix, depth + 1)?;
                    self.emit("]");
                }
                self.text.push_str(r"\end{theorem}");
                self.paragraph();
                self.render(after, depth + 1)?;
                self.render(content, depth + 1)?;
                self.render(&def.close, depth + 1)?;
                if prior != self.body_face {
                    self.set_body_face(prior);
                }
                return Ok(Some(tail));
            }
        }
        // Separate control words from adjacent text, but keep wrappers around
        // a whole table or list in the same scanner invocation.
        let expanded = format!("{open}\n{body}\n{}", def.close);
        ensure!(
            expanded.len() < 8 * 1024 * 1024,
            "Environment expansion limit"
        );
        self.render(&expanded, depth + 1)?;
        if self.body_face != prior {
            self.set_body_face(prior);
        }
        // The scanner only sees the expansion up to the end of the
        // closing list. Apply its paragraph continuation to the outer tail.
        if ["center", "flushright", "flushleft", "quote", "quotation"]
            .iter()
            .any(|kind| def.close.trim_end().ends_with(&format!(r"\end{{{kind}}}")))
        {
            self.after_list_block(tail);
        }
        self.notes.insert(format!("環境定義を展開: {name}"));
        Ok(Some(tail))
    }

    pub(super) fn section_start(&mut self) {
        self.extensions.section += 1;
        for (count, parent) in self.extensions.counters.values_mut() {
            if parent == "section" {
                *count = 0;
            }
        }
    }

    pub(super) fn document_counter<'s>(&mut self, cmd: &str, args: &'s str) -> Option<&'s str> {
        if self.slides || !matches!(cmd, "setcounter" | "addtocounter") {
            return None;
        }
        let (name, tail) = group(args)?;
        let name = name.trim();
        if !matches!(
            name,
            "part"
                | "chapter"
                | "section"
                | "subsection"
                | "subsubsection"
                | "equation"
                | "figure"
                | "table"
        ) || self.extensions.counters.contains_key(name)
        {
            return None;
        }
        let (number, tail) = group(tail)?;
        let value = number
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|n| (-999999..=999999).contains(n))?;
        let add = cmd == "addtocounter";
        if name == "section" {
            self.extensions.section = if add {
                self.extensions.section + value
            } else {
                value
            };
        }
        let op = if add { "add_counter" } else { "set_counter" };
        self.paragraph();
        self.emit(format!(r#"\{op}("{name}", {value})"#));
        self.paragraph();
        Some(tail)
    }

    pub(super) fn counter<'s>(&mut self, cmd: &str, t: &'s str) -> Option<&'s str> {
        if matches!(cmd, "stepcounter" | "refstepcounter" | "setcounter") {
            let (key, t) = group(t)?;
            let (count, _) = self.extensions.counters.get_mut(key)?;
            if cmd == "setcounter" {
                let (v, tail) = group(t)?;
                *count = v.trim().parse().ok()?;
                return Some(tail);
            }
            *count = count.saturating_add(1);
            return Some(t);
        }
        let key = cmd.strip_prefix("the")?;
        let (value, parent) = self.extensions.counters.get(key)?;
        let num = match self.macros.get(cmd) {
            Some((0, fmt))
                if fmt == &format!("\\thesection.\\arabic{{{key}}}") && parent == "section" =>
            {
                format!("{}.{value}", self.extensions.section)
            }
            None => value.to_string(),
            _ => return None,
        };
        self.text.push_str(&num);
        Some(jsclasses::after_control_word(t))
    }

    pub(super) fn hrule<'s>(&mut self, cmd: &str, t: &'s str) -> Option<&'s str> {
        let js = self.layout.js.as_ref()?;
        let (rgb, mut tail) = match cmd {
            "hrule" => ([0, 0, 0], t),
            "color" => {
                let (name, rest) = group(t)?;
                let ("hrule", tail) = command(rest.trim_start())? else {
                    return None;
                };
                let palette = &self.text[..self.preamble_end];
                let rgb = theme::color(palette, name).unwrap_or([0; 3]);
                (rgb, tail)
            }
            _ => return None,
        };
        let [r, g, b] = rgb;
        let mut w = (self.pane.unwrap_or(js.measure) * 1000.).round() as i32;
        let mut h = js.space(".4pt")?;
        let mut plain = rgb == [0; 3];
        loop {
            let rest = tail.trim_start();
            let (key, after) = ["width", "height", "depth"]
                .iter()
                .find_map(|&k| rest.strip_prefix(k).map(|s| (k, s)))
                .unwrap_or(("", rest));
            if key.is_empty() {
                break;
            }
            plain = false;
            let after = after.trim_start();
            let len = after
                .bytes()
                .take_while(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, b'.' | b'-')
                        || key == "width" && *c == b'\\'
                })
                .count();
            let v = &after[..len];
            if key == "width" {
                w = js.column_width(v)?;
            } else if key == "height" {
                h = js.space(v)?;
            } else {
                h = h.checked_add(js.space(v)?)?;
            }
            tail = &after[len..];
        }
        self.paragraph();
        if plain {
            self.emit(r"\hrule()");
            self.paragraph();
        } else if h > 0 && w > 0 {
            self.emit(format!(
                "\\horizontal_rule({},{},{r},{g},{b})",
                (w + 1) / 2,
                (h + 1) / 2
            ));
            self.paragraph();
        }
        Some(jsclasses::after_control_word(tail))
    }
}

struct CountedHead<'a> {
    counter: &'a str,
    title: String,
    suffix: &'a str,
    pre: &'a str,
    post: &'a str,
    after: &'a str,
    key: &'a str,
    content: &'a str,
}

fn counted_head<'a>(open: &'a str, body: &'a str) -> Option<CountedHead<'a>> {
    let (pre, t) = open.split_once(r"\refstepcounter")?;
    let (name, t) = group(t)?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let (post, t) = t.split_once(r"\textbf")?;
    let (text, after) = group(t)?;
    if !after
        .trim()
        .replace(r"\par", "")
        .replace(r"\nobreak", "")
        .replace(r"\smallskip", "")
        .trim()
        .is_empty()
    {
        return None;
    }
    let (title, suffix) = text.split_once(&format!("\\the{name}"))?;
    let (key, body) = group(body.trim_start().strip_prefix(r"\label")?)?;
    Some(CountedHead {
        counter: name,
        title: jsclasses::heading(title)?,
        suffix,
        pre,
        post,
        after,
        key,
        content: body,
    })
}

// A printed step uses its own counter. The visible prefix belongs to
// the heading; the remainder is editable text, not a frozen number.
struct Step<'a> {
    counter: &'a str,
    title: String,
    suffix: &'a str,
    before: &'a str,
    key: &'a str,
    color: Option<&'a str>,
    gap: bool,
}
fn step(body: &str) -> Option<Step<'_>> {
    let (before, rest) = body.split_once(r"\refstepcounter")?;
    let (counter, t) = group(rest)?;
    if counter.is_empty() || !counter.bytes().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let (key, rest) = group(t.trim_start().strip_prefix(r"\label")?)?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix(r"\noindent").unwrap_or(rest).trim_start();
    let (color, content, tail) = if let Some(ink) = rest.strip_prefix(r"\textcolor") {
        let (color, after) = group(ink)?;
        let (text, tail) = group(after)?;
        (Some(color), text, tail)
    } else {
        (None, rest, "")
    };
    let (text, after) = group(content.trim().strip_prefix(r"\textbf")?)?;
    if !matches!(after.trim(), "" | r"\quad") || !matches!(tail.trim(), "" | r"\quad") {
        return None;
    }
    let gap = after.trim() == r"\quad" || tail.trim() == r"\quad";
    let (title, suffix) = text.split_once(&format!("\\the{counter}"))?;
    let title = jsclasses::heading(title.trim())?;
    if title.is_empty() || !title.chars().all(|c| c.is_alphanumeric() || c == ' ') {
        return None;
    }
    Some(Step {
        counter,
        title,
        suffix,
        before,
        key,
        color,
        gap,
    })
}

impl Document {
    pub(super) fn numbered_step(
        &mut self,
        cmd: &str,
        body: &str,
        args: &[&str],
        next: &str,
        depth: usize,
    ) -> Result<bool> {
        if self.layout.js.is_none() || !body.contains(r"\textbf") {
            return Ok(false);
        }
        let Some(body) = substitute(body, args) else {
            return Ok(false);
        };
        let Some(Step {
            counter,
            title,
            suffix,
            before,
            key,
            color,
            gap,
        }) = step(&body)
        else {
            return Ok(false);
        };
        let Some((_, parent)) = self.extensions.counters.get(counter) else {
            return Ok(false);
        };
        let family = match parent.as_str() {
            "" => "texdoc",
            "section" => "texsec",
            "chapter" => "texchap",
            _ => return Ok(false),
        };
        if self
            .macros
            .get(&format!("the{counter}"))
            .is_some_and(|(n, body)| *n != 0 || body.trim() != format!("\\arabic{{{counter}}}"))
        {
            return Ok(false);
        }
        self.render(before, depth + 1)?;
        let color = color.and_then(|s| theme::color(&self.text[..self.preamble_end], s));
        let tail = next.trim_start();
        let run_in = !tail.starts_with(r"\par")
            && next[..next.len() - tail.len()]
                .bytes()
                .filter(|&c| c == b'\n')
                .count()
                < 2;
        self.step_head(
            counter,
            &title,
            family,
            key,
            statements::StepHeading {
                command: cmd.to_owned(),
                ink: color,
                gap,
                run_in,
            },
        );
        self.render(suffix, depth + 1)?;
        self.text.push_str(r"\end{theorem}");
        self.paragraph();
        Ok(true)
    }
}
