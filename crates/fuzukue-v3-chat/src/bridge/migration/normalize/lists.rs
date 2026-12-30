//! A simple enumitem list keeps ordinary Yumark list items. Its style
//! belongs to the group, not to the current position of any item.
use super::*;

/// enumitem applies global, depth, kind, and kind-at-depth defaults in
/// that order. Explicit options on a list override the preamble.
#[derive(Default)]
pub(super) struct Defaults {
    settings: BTreeMap<(String, usize), String>,
    previous: BTreeMap<usize, Continuation>,
    series: BTreeMap<String, Continuation>,
}

#[derive(Clone, Default)]
struct Continuation {
    next: u32,
    // Only explicit options are replayed by resume*. The current defaults
    // are applied again at the depth of the new list.
    options: BTreeMap<String, String>,
}

struct Resolved<'a> {
    settings: BTreeMap<&'a str, &'a str>,
    start: Option<u32>,
    series: Option<Series>,
    history: Continuation,
}

enum Series {
    Declare(String),
    Resume(String),
}

impl Defaults {
    pub fn declare<'a>(&mut self, t: &'a str) -> Option<&'a str> {
        let starred = t.starts_with('*');
        let t = t.strip_prefix('*').unwrap_or(t);
        let (scope, t) = option(t).unwrap_or(("", t));
        let (args, rest) = group(t)?;
        let mut kinds = vec![];
        let mut levels = vec![];
        for key in scope.split(',').map(str::trim) {
            match key {
                "" => (),
                "enumerate" | "itemize" | "description" => kinds.push(key),
                _ => {
                    let Some(level) = key.parse::<usize>().ok().filter(|n| (1..=16).contains(n))
                    else {
                        return Some(rest);
                    };
                    levels.push(level);
                }
            }
        }
        if kinds.is_empty() {
            kinds.push("");
        }
        if levels.is_empty() {
            levels.push(0);
        }
        for kind in kinds {
            for &level in &levels {
                let current = self.settings.entry((kind.to_string(), level)).or_default();
                if starred && !current.is_empty() {
                    current.push(',');
                } else {
                    current.clear();
                }
                current.push_str(args);
            }
        }
        Some(rest)
    }

    fn resolve<'a>(&'a self, kind: &str, level: usize, args: &'a str) -> Option<Resolved<'a>> {
        let mut resolved = BTreeMap::new();
        for (name, depth) in [("", 0), ("", level), (kind, 0), (kind, level)] {
            if let Some(values) = self.settings.get(&(name.to_owned(), depth)) {
                for arg in values.split(',').map(str::trim) {
                    let (k, v) = arg.split_once('=').unwrap_or((arg, ""));
                    resolved.insert(k.trim(), v.trim());
                }
            }
        }
        let mut explicit = BTreeMap::new();
        for arg in args.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (k, v) = arg.split_once('=').unwrap_or((arg, ""));
            if explicit.insert(k.trim(), v.trim()).is_some() {
                return None;
            }
        }
        let mut result = Resolved {
            settings: resolved,
            start: None,
            series: None,
            history: Continuation::default(),
        };
        if kind == "enumerate" {
            let declare = explicit.remove("series");
            let plain = explicit.remove("resume");
            let starred = explicit.remove("resume*");
            if [declare, plain, starred].into_iter().flatten().count() > 1 {
                return None;
            }
            if let Some(name) = declare.or(plain).or(starred) {
                if !name.is_empty() {
                    if name.len() > 64
                        || !name
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"-_:.".contains(&c))
                    {
                        return None;
                    }
                    result.series = Some(if declare.is_some() {
                        Series::Declare(name.to_owned())
                    } else {
                        Series::Resume(name.to_owned())
                    });
                } else if declare.is_some() {
                    return None;
                }
            }
            let prior = match plain.or(starred) {
                None => None,
                Some("") => self.previous.get(&level),
                Some(name) => Some(self.series.get(name)?),
            };
            if let Some(prior) = prior {
                result.start = Some(prior.next);
                result.settings.remove("start");
                if starred.is_some() {
                    result
                        .settings
                        .extend(prior.options.iter().map(|(k, v)| (k.as_str(), v.as_str())));
                }
            }
            // Overrides on a starred continuation affect this list alone.
            result.history.options = if let Some(prior) = prior.filter(|_| starred == Some("")) {
                prior.options.clone()
            } else {
                explicit
                    .iter()
                    .filter(|(k, _)| **k != "start")
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect()
            };
        }
        result.settings.extend(explicit);
        Some(result)
    }

    // Sequence::read can be speculative inside a theorem. Advance a
    // counter only after the actual list and its children were emitted.
    fn finish(
        &mut self,
        level: usize,
        ordered: bool,
        series: Option<Series>,
        history: Continuation,
    ) {
        self.previous.retain(|depth, _| *depth <= level);
        if ordered {
            match series {
                Some(Series::Declare(name)) => {
                    self.series.insert(name, history.clone());
                }
                Some(Series::Resume(name)) => {
                    if let Some(saved) = self.series.get_mut(&name) {
                        saved.next = history.next;
                    }
                }
                None => (),
            }
            self.previous.insert(level, history);
        }
    }
}

/// A block list owns the paragraphs and displays between its items.
/// Skip whole groups, math and nested environments before looking for the
/// next item. An inner enumerate must not advance the enclosing counter.
pub(super) struct Sequence<'a> {
    ordered: bool,
    terms: Option<Vec<Option<&'a str>>>,
    options: Vec<String>,
    start: u32,
    series: Option<Series>,
    history: Continuation,
    values: Vec<&'a str>,
}

fn length_option(doc: &Document, name: &str, value: &str) -> Option<String> {
    if doc.layout.ams.is_some() {
        if let Some(pt) = value.strip_suffix("pt") {
            let n = pt.trim().parse::<f32>().ok()?;
            return (0.0..=500.).contains(&n).then(|| format!("{name}_pt={n}"));
        }
    }
    let n = if let Some(em) = value.strip_suffix("em") {
        em.trim().parse::<f32>().ok()?
    } else if let Some(js) = &doc.layout.js {
        (f64::from(js.space(value)?) / js.em()).round() as f32 / 1000.
    } else {
        value.strip_suffix("pt")?.trim().parse::<f32>().ok()? / 10.
    };
    (0.0..=50.).contains(&n).then(|| format!("{name}={n}"))
}

fn upright(label: &str) -> &str {
    label
        .strip_prefix(r"\textup")
        .and_then(group)
        .filter(|(_, rest)| rest.trim().is_empty())
        .map_or(label, |(s, _)| s.trim())
}

// A series of \item[\textbf{...}] entries has terms and no automatic
// markers. A description's label is already bold. Only remove a single
// complete wrapper, never mixed styling within a label.
fn bold_term(label: &str) -> Option<&str> {
    let (inner, rest) = group(label.strip_prefix(r"\textbf")?)?;
    (!inner.trim().is_empty() && rest.trim().is_empty()).then_some(inner)
}

// A one-level item command can own several paragraphs. Expand the whole
// list before scanning item boundaries so the answer remains inside its
// item and later commands do not each open a new list. Accept only a
// sequence of complete calls, with bounded expansion.
pub(super) fn macro_items<'a>(
    doc: &Document,
    kind: &str,
    tail: &'a str,
) -> Option<(String, &'a str)> {
    let (_, content) = option(tail).unwrap_or(("", tail));
    let first = content.trim_start();
    if !first.starts_with('%') && !doc.macros.contains_key(command(first)?.0) {
        return None;
    }
    let (mut body, after) = environments::parts(content, kind)?;
    let mut out = tail[..tail.len() - content.len()].to_owned();
    let mut count = 0;
    loop {
        body = body.trim_start();
        if body.starts_with('%') {
            body = body.split_once('\n').map_or("", |p| p.1);
            continue;
        }
        if body.is_empty() {
            break;
        }
        let (name, mut args) = command(body)?;
        let (arity, template) = doc.macros.get(name)?;
        if *arity > 9
            || doc.defaults.contains_key(name)
            || command(template.trim_start())?.0 != "item"
        {
            return None;
        }
        let mut values = Vec::new();
        for _ in 0..*arity {
            let (value, rest) = group(args)?;
            values.push(value);
            args = rest;
        }
        let item = environments::substitute(template, &values)?;
        if out.len() + item.len() > 8 * 1024 * 1024 || count >= 4096 {
            return None;
        }
        out.push('\n');
        out.push_str(&item);
        count += 1;
        body = args;
    }
    if count == 0 {
        return None;
    }
    out.push_str(&format!("\n\\end{{{kind}}}"));
    Some((out, after))
}

fn marker(label: &str) -> Option<&'static str> {
    let label = upright(label);
    Some(match label {
        r"(\roman*)" => "(i)",
        r"(\Roman*)" => "(I)",
        r"(\alph*)" => "(a)",
        r"(\Alph*)" => "(A)",
        r"(\arabic*)" => "(1)",
        r"\arabic*)" => "1)",
        r"\arabic*." => "1.",
        r"\alph*." => "a.",
        r"\Alph*." => "A.",
        _ => return None,
    })
}

// An optional \item label can be arbitrary prose. Infer a counter only
// when every item agrees, including the delimiters and letter case.
fn explicit_style(labels: &[Option<&str>]) -> Option<&'static str> {
    let style = match upright(labels.first().copied()??) {
        "(a)" => "(a)",
        "(A)" => "(A)",
        "a." => "a.",
        "A." => "A.",
        "(i)" => "(i)",
        "(I)" => "(I)",
        "(1)" => "(1)",
        "1." => "1.",
        "1)" => "1)",
        _ => return None,
    };
    for (i, label) in labels.iter().enumerate() {
        let n = i + 1;
        let wanted = match style {
            "(i)" | "(I)" if n < 40 => {
                let s = format!(
                    "({}{})",
                    "x".repeat(n / 10),
                    ["", "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix"][n % 10]
                );
                if style == "(I)" {
                    s.to_ascii_uppercase()
                } else {
                    s
                }
            }
            "(a)" | "(A)" | "a." | "A." if n <= 26 => {
                let c = char::from(if style.contains('A') { b'A' } else { b'a' } + i as u8);
                if style.ends_with('.') {
                    format!("{c}.")
                } else {
                    format!("({c})")
                }
            }
            "(1)" | "1." | "1)" => style.replace('1', &n.to_string()),
            _ => return None,
        };
        if upright((*label)?) != wanted {
            return None;
        }
    }
    Some(style)
}

impl<'a> Sequence<'a> {
    pub fn read(doc: &Document, kind: &str, tail: &'a str) -> Option<(Self, &'a str)> {
        let (args, tail) = option(tail).unwrap_or(("", tail));
        let (mut body, rest) = environments::parts(tail, kind)?;
        let ordered = kind == "enumerate";
        let mut options = vec![];
        let mut bound = 100_000;
        let Resolved {
            mut settings,
            start: resumed,
            series,
            mut history,
        } = doc.list_defaults.resolve(kind, doc.list_depth + 1, args)?;
        // These assignments belong to the open list. Letting the ordinary
        // paragraph parser see them splits every item into a new list and
        // leaks its parskip into the prose that follows.
        loop {
            body = body.trim_start();
            if body.starts_with('%') {
                body = opaque(body)?;
                continue;
            }
            let Some(("setlength", tail)) = command(body) else {
                break;
            };
            let (name, tail) = group(tail)?;
            let (value, tail) = group(tail)?;
            let key = match name.trim() {
                r"\itemsep" => "itemsep",
                r"\parskip" | r"\parsep" => "parsep",
                r"\topsep" => "topsep",
                r"\partopsep" => "partopsep",
                _ => return None,
            };
            settings.insert(key, value.trim());
            body = tail;
        }
        let mut start = resumed.unwrap_or(1);
        for (key, value) in settings {
            match key {
                "" => {}
                "label" if ordered => {
                    let label = marker(value)?;
                    bound = match label {
                        "(i)" | "(I)" => 3999,
                        "(a)" | "(A)" | "a." | "A." => 26,
                        _ => 100_000,
                    };
                    options.push(format!(r#"label="{label}""#));
                    if doc.layout.js.is_some() && upright(value) != value {
                        options.push("upright=true".into());
                    }
                }
                "label" if value == r"\textbullet" => {}
                "start" if ordered => {
                    start = value.parse::<u32>().ok()?;
                }
                "nosep" => options.push("compact=true".into()),
                "noitemsep" => options.push("spacing=0".into()),
                "leftmargin" if value == "*" => (),
                "leftmargin" => options.push(length_option(doc, "margin", value)?),
                "itemsep" => options.push(length_option(doc, "spacing", value)?),
                "topsep" => options.push(length_option(doc, "around", value)?),
                "parsep" | "partopsep" if matches!(value, "0pt" | "0em" | "0") => (),
                _ => return None,
            }
        }
        if start != 1 {
            options.push(format!("start={start}"));
        }
        let mut seen = std::collections::BTreeSet::new();
        if options
            .iter()
            .any(|arg| !seen.insert(arg.split('=').next().unwrap_or("").trim_end_matches("_pt")))
        {
            return None;
        }
        let mut s = body;
        let mut last = None;
        let mut values = vec![];
        let mut explicit = vec![];
        while !s.is_empty() {
            if let Some(tail) = opaque(s)
                .or_else(|| s.starts_with('{').then(|| group(s)).flatten().map(|v| v.1))
                .or_else(|| math(s).map(|v| v.3))
            {
                s = tail;
            } else if let Some((cmd, t)) = command(s) {
                match cmd {
                    "begin" => {
                        let (name, tail) = group(t)?;
                        s = environments::parts(tail, name)?.1;
                    }
                    "item" => {
                        let (label, t) =
                            option(t).map_or((None, t), |(label, tail)| (Some(label.trim()), tail));
                        explicit.push(label);
                        let at = body.len() - s.len();
                        if let Some(first) = last {
                            values.push(body[first..at].trim());
                        } else if !body[..at].trim().is_empty() {
                            return None;
                        }
                        last = Some(body.len() - t.len());
                        s = t;
                    }
                    _ => s = t,
                }
            } else {
                s = &s[s.chars().next()?.len_utf8()..];
            }
        }
        values.push(body[last?..].trim());
        let mut description = kind == "description";
        if !description && start == 1 && explicit.iter().all(|v| v.and_then(bold_term).is_some()) {
            // Keep the enumerate history even though this particular
            // block never consumes a number.
            description = true;
            options.retain(|s| !s.starts_with("label=") && s != "upright=true");
            for term in &mut explicit {
                *term = term.and_then(bold_term);
            }
        } else if !description && explicit.iter().any(Option::is_some) {
            if !ordered || start != 1 {
                return None;
            }
            let label = explicit_style(&explicit)?;
            options.retain(|s| !s.starts_with("label=") && s != "upright=true");
            if doc.layout.js.is_some() {
                let mut labels = explicit.iter().flatten().map(|s| upright(s) != *s);
                let first = labels.next()?;
                if labels.any(|upright| upright != first) {
                    return None;
                }
                if first {
                    options.insert(0, "upright=true".into());
                }
            }
            options.insert(0, format!(r#"label="{label}""#));
            bound = 100_000;
        }
        if start == 0
            || start as usize + values.len() - 1 > bound
            || values.iter().any(|v| v.is_empty())
        {
            return None;
        }
        // \item[custom] does not step the enumerate counter.
        history.next = start + explicit.iter().filter(|v| v.is_none()).count() as u32;
        Some((
            Self {
                ordered,
                terms: description.then_some(explicit),
                options,
                start,
                series,
                history,
                values,
            },
            rest,
        ))
    }

    pub fn write(self, doc: &mut Document, depth: usize) -> Result<()> {
        let native = doc.layout.js.is_some() || doc.layout.ams.is_some();
        let name = if self.terms.is_some() {
            if native {
                "description"
            } else {
                "description_list"
            }
        } else {
            match (self.ordered, native) {
                (true, true) => "enumerate",
                (false, true) => "itemize",
                (true, false) => "numbered_list",
                (false, false) => "bullet_list",
            }
        };
        let opts = if self.options.is_empty() {
            String::new()
        } else {
            format!("({})", self.options.join(", "))
        };
        doc.paragraph();
        doc.list_boundaries.insert(doc.markers.len());
        doc.emit(format!("\\{name}{opts}{{"));
        doc.list_depth += 1;
        for (i, body) in self.values.iter().enumerate() {
            doc.paragraph();
            doc.list_boundaries.insert(doc.markers.len());
            if self.ordered && self.terms.is_none() {
                doc.emit(format!("{}. ", self.start + i as u32));
            } else {
                doc.emit("- ");
            }
            if let Some(term) = self
                .terms
                .as_ref()
                .and_then(|v| v[i])
                .filter(|s| !s.is_empty())
            {
                let term = group(term)
                    .filter(|(_, t)| t.trim().is_empty())
                    .map_or(term, |p| p.0);
                doc.emit(r"\term[");
                if term.contains(['[', ']']) && !term.contains(['\\', '$', '{', '}']) {
                    doc.emit(format!(r#"\chars("{}")"#, verbatim::quoted(term, false)));
                } else {
                    doc.render_title(term, depth + 1)?;
                }
                doc.emit("] ");
            }
            doc.render(body, depth + 1)?;
        }
        doc.list_depth -= 1;
        doc.paragraph();
        doc.list_boundaries.insert(doc.markers.len());
        doc.emit("}");
        doc.paragraph();
        doc.list_defaults
            .finish(doc.list_depth + 1, self.ordered, self.series, self.history);
        Ok(())
    }
}

#[test]
fn grouped_item_macros_keep_the_counter_and_the_whole_answer() {
    let mut doc = Document::default();
    doc.macros.insert(
        "pair".into(),
        (
            2,
            r"\item[\textbf{Q.}] #1\par\noindent\textbf{A.}\ #2".into(),
        ),
    );
    let s = r"[leftmargin=2.2em,label=\arabic*.,itemsep=6pt]
\pair{First}{With $x$}
% \pair{ignore}{me}
\pair{Second}{\emph{Answer}}\end{enumerate}Tail";
    let (expanded, tail) = macro_items(&doc, "enumerate", s).unwrap();
    assert_eq!(tail, "Tail");
    let (list, rest) = Sequence::read(&doc, "enumerate", &expanded).unwrap();
    assert_eq!(rest, "");
    assert_eq!(list.options, ["spacing=0.6", "margin=2.2"]);
    assert_eq!(list.terms.unwrap(), [Some("Q."), Some("Q.")]);
    assert_eq!(list.history.next, 1);
    assert_eq!(
        list.values[1],
        r"Second\par\noindent\textbf{A.}\ \emph{Answer}"
    );
    for bad in [
        r"\pair{One}\end{enumerate}",
        r"\pair{One}{Two}\unknown\end{enumerate}",
    ] {
        assert!(macro_items(&doc, "enumerate", bad).is_none());
    }
}

#[test]
fn ams_list_lengths_keep_their_units_for_each_dimension() -> Result<()> {
    let doc = Document::parse(
        r"\documentclass[11pt]{amsart}
\usepackage{enumitem}
\setlist[enumerate]{leftmargin=2em,itemsep=3pt,topsep=5pt}
\begin{document}Title.\end{document}",
        false,
    )?;
    let (block, _) =
        Sequence::read(&doc, "enumerate", r"\item One\item Two\end{enumerate}").unwrap();
    assert_eq!(block.options, ["spacing_pt=3", "margin=2", "around_pt=5"]);
    let (block, _) = Sequence::read(
        &doc,
        "enumerate",
        r"[leftmargin=18.25pt,itemsep=.5em]\setlength{\topsep}{0pt}\item One\end{enumerate}",
    )
    .unwrap();
    assert_eq!(
        block.options,
        ["spacing=0.5", "margin_pt=18.25", "around_pt=0"]
    );
    assert!(Sequence::read(
        &doc,
        "enumerate",
        r"[itemsep=NaNpt]\item One\end{enumerate}"
    )
    .is_none());
    Ok(())
}

#[test]
fn comments_before_the_first_item_preserve_the_list_options() {
    let mut doc = Document::default();
    doc.list_defaults
        .declare("[enumerate]{leftmargin=2em,itemsep=.25em}")
        .unwrap();
    let (list, _) = Sequence::read(
        &doc,
        "enumerate",
        "[label=(\\roman*)] % keep this label\r\n\
         \\setlength{\\itemsep}{.5em} % override\r\n\
         % \\item hidden\r\n\\item A\\item B\\end{enumerate}",
    )
    .unwrap();
    assert_eq!(list.values, ["A", "B"]);
    assert_eq!(list.options, ["spacing=0.5", "label=\"(i)\"", "margin=2"]);
}

#[test]
fn local_lengths_keep_items_in_one_list_and_override_preamble_defaults() {
    let mut doc = Document::default();
    doc.list_defaults
        .declare("[itemize]{itemsep=.5em}")
        .unwrap();
    let (block, after) = Sequence::read(
        &doc,
        "itemize",
        r" \setlength{\itemsep}{0pt}\setlength{\parskip}{0pt}
        \item One
        \item Two\end{itemize}After.",
    )
    .unwrap();
    assert_eq!(block.values, ["One", "Two"]);
    assert_eq!(block.options, ["spacing=0"]);
    assert_eq!(after, "After.");
    let (normal, _) = Sequence::read(&doc, "itemize", r"\item Later\end{itemize}").unwrap();
    assert_eq!(normal.options, ["spacing=0.5"]);
}

#[test]
fn js_list_labels_keep_explicit_upright_independent_of_the_body() -> Result<()> {
    let doc = Document::parse(
        r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{enumitem}
\begin{document}本文。\end{document}",
        false,
    )?;
    for (spec, expected) in [
        (r"[label=(\alph*)]\item 一\item 二", false),
        (r"[label=\textup{(\alph*)}]\item 一\item 二", true),
        (r"\item[\textup{(a)}] 一\item[\textup{(b)}] 二", true),
    ] {
        let src = format!(r"{spec}\end{{enumerate}}");
        let (list, _) = Sequence::read(&doc, "enumerate", &src).unwrap();
        assert_eq!(list.options[0], r#"label="(a)""#);
        assert_eq!(list.options.iter().any(|s| s == "upright=true"), expected);
    }
    Ok(())
}

#[test]
fn outer_counter_ignores_nested_lists_and_literal_item_tokens() {
    let source = r"[label=\textup{(\alph*)},start=3]
\item A \begin{itemize}\item b\item c\end{itemize}
\item B \texttt{\item} \end{enumerate}after";
    let (list, rest) = Sequence::read(&Document::default(), "enumerate", source).unwrap();
    assert_eq!(rest, "after");
    assert_eq!(list.values.len(), 2);
    assert_eq!(list.options, [r#"label="(a)""#, "start=3"]);
    for bad in [
        r"[start=0]\item One\end{enumerate}",
        r"[label=(\alph*),start=26]\item A\item B\end{enumerate}",
        r"[label=(\roman*),label=(\alph*)]\item A\end{enumerate}",
        r"\item[other] A\end{enumerate}",
        r"\item[(a)] A\item[(c)] C\end{enumerate}",
        r"\item[(i)] A\item x\end{enumerate}",
        r"\item \begin{enumerate}\item B\end{enumerate}",
    ] {
        assert!(
            Sequence::read(&Document::default(), "enumerate", bad).is_none(),
            "{bad}"
        );
    }
}

#[test]
fn enumitem_scopes_merge_and_labelled_items_stay_together() {
    let mut doc = Document::default();
    doc.list_defaults
        .declare("{leftmargin=2em,topsep=0.3em}")
        .unwrap();
    doc.list_defaults
        .declare("[enumerate]{itemsep=.25em,topsep=0.4em}")
        .unwrap();
    doc.list_defaults
        .declare(r"[enumerate,2]{label=(\roman*)}")
        .unwrap();
    let (list, rest) = Sequence::read(
        &doc,
        "enumerate",
        r"[leftmargin=3em]\item[(a)] One \[x\] Two.\item[\textup{(b)}] Three.\end{enumerate}tail",
    )
    .unwrap();
    assert_eq!(rest, "tail");
    assert_eq!(
        list.options,
        [r#"label="(a)""#, "spacing=0.25", "margin=3", "around=0.4"]
    );
    assert_eq!(list.values, [r"One \[x\] Two.", "Three."]);
    doc.list_depth = 1;
    let (list, _) = Sequence::read(&doc, "enumerate", r"\item Text\end{enumerate}").unwrap();
    assert!(list.options.contains(&r#"label="(i)""#.to_string()));
}

#[test]
fn enumitem_resume_only_advances_after_writing_the_outer_list() {
    let mut doc = Document::default();
    doc.list_defaults
        .declare("[enumerate]{leftmargin=2em,topsep=.4em}")
        .unwrap();
    let first = r"[label=(\alph*),start=2]\item One
\begin{enumerate}\item Inner\item Inner\end{enumerate}
\item Two\end{enumerate}";
    let resume = r"[resume]\item Again\end{enumerate}";
    let (list, _) = Sequence::read(&doc, "enumerate", first).unwrap();
    assert_eq!(
        Sequence::read(&doc, "enumerate", resume).unwrap().0.start,
        1
    );
    list.write(&mut doc, 0).unwrap();
    let (list, _) = Sequence::read(&doc, "enumerate", resume).unwrap();
    assert_eq!(list.start, 4);
    assert!(list.options.contains(&"around=0.4".to_owned()));
    assert!(!list.options.iter().any(|v| v.starts_with("label=")));
    let starred = r"[resume*,leftmargin=3em]\item Again\end{enumerate}";
    let (list, _) = Sequence::read(&doc, "enumerate", starred).unwrap();
    assert!(list.options.contains(&r#"label="(a)""#.to_owned()));
    assert!(list.options.contains(&"margin=3".to_owned()));
    assert_eq!(list.start, 4);
    list.write(&mut doc, 0).unwrap();
    let (list, _) =
        Sequence::read(&doc, "enumerate", r"[resume*]\item Next\end{enumerate}").unwrap();
    assert_eq!(list.start, 5);
    assert!(list.options.contains(&"margin=2".to_owned()));
}

#[test]
fn enumitem_named_resume_keeps_the_initial_series_style() {
    let mut doc = Document::default();
    for input in [
        r"[series=cases,label=(\roman*),start=3]\item A\item B\end{enumerate}",
        r"\item Unrelated\end{enumerate}",
        r"[resume=cases,label=(\alph*)]\item C\end{enumerate}",
    ] {
        let (list, _) = Sequence::read(&doc, "enumerate", input).unwrap();
        list.write(&mut doc, 0).unwrap();
    }
    let (list, _) =
        Sequence::read(&doc, "enumerate", r"[resume*=cases]\item D\end{enumerate}").unwrap();
    assert_eq!(list.start, 6);
    assert!(list.options.contains(&r#"label="(i)""#.to_owned()));
    for bad in [
        r"[series=]\item Bad\end{enumerate}",
        r"[series=a,resume*]\item Bad\end{enumerate}",
        r"[resume,resume*]\item Bad\end{enumerate}",
        r"[resume*=absent]\item Bad\end{enumerate}",
        r"[series=\input{x}]\item Bad\end{enumerate}",
        r"[resume*=cases,start=4000]\item Bad\end{enumerate}",
    ] {
        assert!(Sequence::read(&doc, "enumerate", bad).is_none(), "{bad}");
    }
}

pub(super) struct Items<'a> {
    style: &'static str,
    left: i32,
    sep: i32,
    start: u32,
    pub values: Vec<&'a str>,
}

impl<'a> Items<'a> {
    pub fn read(doc: &Document, kind: &str, tail: &'a str) -> Option<(Self, &'a str)> {
        let js = doc.layout.js.as_ref()?;
        let (args, tail) = option(tail).unwrap_or(("", tail));
        let (body, rest) = tail.split_once(&format!("\\end{{{kind}}}"))?;
        if body.contains(r"\begin{") || body.contains("\n\n") || body.contains(r"\[") {
            return None;
        }
        let mut style = if kind == "itemize" {
            "bullet"
        } else {
            "decimal"
        };
        let mut start = 1;
        let mut left = js.space(if js.xe { "2.5em" } else { "3zw" })?;
        let mut sep = if js.xe { js.space("4pt")? } else { 0 };
        for opt in args.split(',') {
            let (key, v) = opt.split_once('=').unwrap_or((opt, ""));
            let v = v.trim();
            match key.trim() {
                "leftmargin" => left = js.space(v)?,
                "itemsep" => sep = js.space(v)?,
                "nosep" | "noitemsep" => sep = 0,
                "label" => {
                    style = match v {
                        r"(\alph*)" => "alpha",
                        r"(\Alph*)" => "Alpha",
                        r"\alph*." => "alpha-dot",
                        r"(\arabic*)" => "paren",
                        r"\arabic*." => "decimal",
                        r"\arabic*)" => "right",
                        r"\textbullet" => "bullet",
                        _ => return None,
                    }
                }
                "start" => start = v.parse().ok()?,
                _ => {}
            }
        }
        if !(1..=100000).contains(&start) || left <= 0 || left as f64 > js.measure * 500. || sep < 0
        {
            return None;
        }
        let mut s = body;
        let mut last = None;
        let mut values = vec![];
        while !s.is_empty() {
            if let Some(tail) = opaque(s)
                .or_else(|| s.starts_with('{').then(|| group(s)).flatten().map(|v| v.1))
                .or_else(|| math(s).map(|v| v.3))
            {
                s = tail;
            } else if let Some((cmd, t)) = command(s) {
                if cmd == "item" {
                    if option(t).is_some() {
                        return None;
                    }
                    if let Some(at) = last {
                        values.push(body[at..body.len() - s.len()].trim());
                    } else if !body[..body.len() - s.len()].trim().is_empty() {
                        return None;
                    }
                    last = Some(body.len() - t.len());
                }
                s = t;
            } else {
                s = &s[s.chars().next()?.len_utf8()..];
            }
        }
        values.push(body[last?..].trim());
        if values.iter().any(|s| s.is_empty()) {
            return None;
        }
        Some((
            Self {
                style,
                left,
                sep,
                start,
                values,
            },
            rest,
        ))
    }

    // amsthm can put the first item and the theorem name on one line.
    // Keep this one inline and start the following native group at n+1.
    pub fn lead(&mut self, doc: &mut Document, depth: usize, proof: bool) -> Result<()> {
        let n = self.start;
        let c = char::from(b'a' + ((n - 1) % 26) as u8);
        let label = match self.style {
            "alpha" => format!("({c})"),
            "Alpha" => format!("({})", c.to_ascii_uppercase()),
            "alpha-dot" => format!("{c}."),
            "paren" => format!("({n})"),
            "right" => format!("{n})"),
            "bullet" => "•".into(),
            _ => format!("{n}."),
        };
        let mut sep = 500;
        if let Some(js) = doc.layout.js.as_ref().filter(|_| proof) {
            // The first nested label is right-aligned inside \leftmargin.
            // Latin Modern widths in thousandths of a quad.
            let em = js.space("1em").unwrap_or(9963).max(1);
            sep = (js.space("0.5zw").unwrap_or(em / 2) * 1000 + em / 2) / em;
            let width: i32 = label
                .chars()
                .map(|c| match c {
                    '.' => 278,
                    '(' | ')' => 389,
                    'A'..='Z' => 750,
                    _ => 500,
                })
                .sum();
            let lead = ((self.left * 1000 + em / 2) / em - sep - width).max(0);
            doc.emit(format!(r"\glue({lead})"));
        }
        doc.emit(format!("\\chars(\"{label}\")"));
        doc.emit(format!(r"\glue({sep})"));
        doc.render(self.values[0], depth + 1)
    }

    pub fn write(self, doc: &mut Document, depth: usize, skip: usize) -> Result<()> {
        if skip >= self.values.len() {
            return Ok(());
        }
        doc.paragraph();
        doc.emit(format!(
            "\\items(\"{}\",{},{},{}){{",
            self.style,
            self.left,
            self.sep,
            self.start + skip as u32
        ));
        for item in self.values.into_iter().skip(skip) {
            doc.paragraph();
            doc.emit(if self.style == "bullet" { "- " } else { "1. " });
            doc.render(item, depth + 1)?;
        }
        doc.paragraph();
        doc.emit("}");
        doc.paragraph();
        Ok(())
    }
}
