//! A simple enumitem list keeps ordinary Yumark list items. Its style
//! belongs to the group, not to the current position of any item.
use super::*;

/// enumitem applies global, depth, kind, and kind-at-depth defaults in
/// that order. Explicit options on a list override the preamble.
#[derive(Default)]
pub(super) struct Defaults {
    settings: BTreeMap<(String, usize), String>,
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
                "enumerate" | "itemize" => kinds.push(key),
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

    fn resolve<'a>(
        &'a self,
        kind: &str,
        level: usize,
        args: &'a str,
    ) -> Option<BTreeMap<&'a str, &'a str>> {
        let mut resolved = BTreeMap::new();
        for (name, depth) in [("", 0), ("", level), (kind, 0), (kind, level)] {
            if let Some(values) = self.settings.get(&(name.to_owned(), depth)) {
                for arg in values.split(',').map(str::trim) {
                    let (k, v) = arg.split_once('=').unwrap_or((arg, ""));
                    resolved.insert(k.trim(), v.trim());
                }
            }
        }
        let mut seen = BTreeSet::new();
        for arg in args.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (k, v) = arg.split_once('=').unwrap_or((arg, ""));
            if !seen.insert(k.trim()) {
                return None;
            }
            resolved.insert(k.trim(), v.trim());
        }
        Some(resolved)
    }
}

/// A block list owns the paragraphs and displays between its items.
/// Skip whole groups, math and nested environments before looking for the
/// next item. An inner enumerate must not advance the enclosing counter.
pub(super) struct Sequence<'a> {
    ordered: bool,
    options: Vec<String>,
    start: u32,
    values: Vec<&'a str>,
}

fn em(doc: &Document, value: &str) -> Option<String> {
    let n = if let Some(em) = value.strip_suffix("em") {
        em.trim().parse::<f32>().ok()?
    } else if let Some(js) = &doc.layout.js {
        (f64::from(js.space(value)?) / js.em()).round() as f32 / 1000.
    } else {
        value.strip_suffix("pt")?.trim().parse::<f32>().ok()? / 10.
    };
    (0.0..=50.).contains(&n).then(|| format!("{n}"))
}

fn upright(label: &str) -> &str {
    label
        .strip_prefix(r"\textup")
        .and_then(group)
        .filter(|(_, rest)| rest.trim().is_empty())
        .map_or(label, |(s, _)| s.trim())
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
        let (body, rest) = environments::parts(tail, kind)?;
        let ordered = kind == "enumerate";
        let mut options = vec![];
        let mut start = 1;
        let mut bound = 100_000;
        let settings = doc.list_defaults.resolve(kind, doc.list_depth + 1, args)?;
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
                }
                "label" if value == r"\textbullet" => {}
                "start" if ordered => {
                    start = value.parse::<u32>().ok()?;
                    options.push(format!("start={start}"));
                }
                "nosep" => options.push("compact=true".into()),
                "noitemsep" => options.push("spacing=0".into()),
                "leftmargin" if value == "*" => (),
                "leftmargin" => options.push(format!("margin={}", em(doc, value)?)),
                "itemsep" => options.push(format!("spacing={}", em(doc, value)?)),
                "topsep" => options.push(format!("around={}", em(doc, value)?)),
                "parsep" | "partopsep" if matches!(value, "0pt" | "0em" | "0") => (),
                _ => return None,
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        if options
            .iter()
            .any(|arg| !seen.insert(arg.split('=').next()))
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
        if explicit.iter().any(Option::is_some) {
            if !ordered || start != 1 {
                return None;
            }
            let label = explicit_style(&explicit)?;
            options.retain(|s| !s.starts_with("label="));
            options.insert(0, format!(r#"label="{label}""#));
            bound = 100_000;
        }
        if start == 0
            || start as usize + values.len() - 1 > bound
            || values.iter().any(|v| v.is_empty())
        {
            return None;
        }
        Some((
            Self {
                ordered,
                options,
                start,
                values,
            },
            rest,
        ))
    }

    pub fn write(self, doc: &mut Document, depth: usize) -> Result<()> {
        let native = doc.layout.js.is_some() || doc.layout.ams.is_some();
        let name = match (self.ordered, native) {
            (true, true) => "enumerate",
            (false, true) => "itemize",
            (true, false) => "numbered_list",
            (false, false) => "bullet_list",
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
            if self.ordered {
                doc.emit(format!("{}. ", self.start + i as u32));
            } else {
                doc.emit("- ");
            }
            doc.render(body, depth + 1)?;
        }
        doc.list_depth -= 1;
        doc.paragraph();
        doc.list_boundaries.insert(doc.markers.len());
        doc.emit("}");
        doc.paragraph();
        Ok(())
    }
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
