//! Text runs inside formulas. Keep nested math and language choices editable.
use super::*;

fn flush(text: &mut String, label: &mut String) {
    if !label.is_empty() {
        text.push_str(&format!("\\text{{{label}}}"));
        label.clear();
    }
}

fn number(s: &str) -> Option<(&str, &str)> {
    let (digits, after) = if s.starts_with('{') {
        group(s)?
    } else {
        s.split_at(s.bytes().take_while(u8::is_ascii_digit).count())
    };
    (!digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit())).then_some((digits, after))
}

fn link(s: &str) -> Option<(&str, &str, &str, &str)> {
    let (url, s) = group(s)?;
    let (key, s) = group(s)?;
    let (caption, after) = group(s)?;
    if url.is_empty()
        || url.len() > 2048
        || url.contains(['\\', '{', '}'])
        || url.chars().any(char::is_control)
        || !label_key(key)
        || caption.is_empty()
        || caption.len() > 128
        || !caption
            .chars()
            .all(|c| c.is_alphanumeric() || "↗→ .:-".contains(c))
    {
        return None;
    }
    Some((url, key, caption, after))
}

fn label_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || ".:-".contains(c))
}

impl Document {
    // Share the recognition of an inline caption with the pTeX
    // endline scanner. None denotes an unrelated definition.
    pub(in super::super) fn linked_caption_has_page(body: &str) -> Option<bool> {
        let compact = body.split_whitespace().collect::<String>();
        let suffix = compact.strip_prefix(r"\hyperref[#1]{#2}")?;
        if !suffix.is_empty() {
            let mut note = suffix.strip_prefix(r"\,")?;
            if let Some(color) = note.strip_prefix(r"\textcolor") {
                let (_, rest) = group(color)?;
                let (value, "") = group(rest)? else {
                    return None;
                };
                note = value;
            } else if let Some((value, "")) = group(note) {
                note = value;
            }
            if note != r"\scriptsizep.\pageref*{#1}" {
                return None;
            }
        }
        Some(!suffix.is_empty())
    }

    // Accept a plain hyperref and transparent two-argument shorthand.
    // The page suffix is an unlinked *logical* page, not a stored digit.
    // Do not guess a macro's meaning from its name.
    pub(super) fn caption_link<'s>(&mut self, cmd: &str, t: &'s str) -> Option<(String, &'s str)> {
        let ((key, tail), page) = if cmd == "hyperref" {
            (option(t.trim_start())?, false)
        } else {
            let (2, body) = self.macros.get(cmd)? else {
                return None;
            };
            if self.defaults.contains_key(cmd) || !body.contains(r"\hyperref") {
                return None;
            }
            (group(t)?, Self::linked_caption_has_page(body)?)
        };
        let (caption, after) = group(tail)?;
        let caption = caption
            .strip_prefix(r"\text")
            .and_then(group)
            .filter(|(_, tail)| tail.is_empty())
            .map_or(caption, |(inner, _)| inner);
        // This is a quoted Yumark argument. Do not emit a second command
        // or consume a marker through a macro argument.
        if key.trim().is_empty()
            || caption.trim().is_empty()
            || caption.len() > 512
            || caption.contains([
                '\\', '"', '{', '}', '$', '%', '#', '&', '^', '_', '~', '\u{e000}', '\u{e001}',
            ])
            || caption.chars().any(char::is_control)
        {
            return None;
        }
        self.numbering
            .caption_commands
            .insert((cmd.to_owned(), page));
        Some((self.math_caption(key, caption, page), after))
    }

    // Select an argument only if the declaration is exactly a projection
    // or a choice of projections using a known switch. The name may vary
    // between preambles. Non-selected branches need no expansion.
    pub(in crate::bridge::migration::normalize) fn selected_argument<'s>(
        &self,
        cmd: &str,
        mut rest: &'s str,
    ) -> Option<(&'s str, &'s str)> {
        let (arity, template) = self.macros.get(cmd)?;
        if !(2..=9).contains(arity) || self.defaults.contains_key(cmd) {
            return None;
        }
        let template = template.trim();
        let selector = if let Some((name, tail)) = command(template) {
            let value = *self.switches.get(name.strip_prefix("if")?)?;
            let (yes, no, after) = branch(tail, &self.switches)?;
            if !after.trim().is_empty() {
                return None;
            }
            if value {
                yes.trim()
            } else {
                no.trim()
            }
        } else {
            template
        };
        let [b'#', n @ b'1'..=b'9'] = selector.as_bytes() else {
            return None;
        };
        let mut selected = None;
        for i in 1..=*arity {
            let (a, tail) = arg(rest)?;
            if i == usize::from(n - b'0') {
                selected = Some(a);
            }
            rest = tail;
        }
        Some((selected?, rest))
    }

    pub(super) fn math_label(&mut self, body: &str, depth: usize) -> Result<()> {
        self.styled_math_label(body, depth, false)
    }

    // TeX accepts a text command as the entire argument of an unbraced
    // script. Keep all of its runs (including nested math) under the script.
    pub(super) fn styled_math_label(
        &mut self,
        body: &str,
        depth: usize,
        display: bool,
    ) -> Result<()> {
        let script = self.text.trim_end().ends_with(['^', '_']);
        if script {
            self.text.push('{');
        }
        self.math_label_runs(body, depth, display && !script)?;
        if script {
            self.text.push('}');
        }
        Ok(())
    }

    fn math_label_runs(&mut self, mut body: &str, depth: usize, display: bool) -> Result<()> {
        ensure!(depth < 48, "数式注記が深すぎます");
        let mut label = String::new();
        while !body.is_empty() {
            if let Some((cmd, t)) = command(body) {
                if let Some((link, tail)) = self.caption_link(cmd, t) {
                    label.push_str(&link);
                    body = tail;
                    continue;
                }
                if let Some((choice, tail)) = self.selected_argument(cmd, t) {
                    flush(&mut self.text, &mut label);
                    self.math_label(choice, depth + 1)?;
                    body = tail;
                    continue;
                }
                if let Some((1, template)) = self.macros.get(cmd) {
                    if !self.defaults.contains_key(cmd)
                        && template.split_whitespace().collect::<String>() == SANS_REFERENCE
                    {
                        if let Some((key, tail)) = group(t) {
                            flush(&mut self.text, &mut label);
                            self.sans_reference(key);
                            body = tail;
                            continue;
                        }
                    }
                }
                if cmd == "urilink" {
                    if let Some((url, key, caption, after)) = link(t) {
                        // A workbook may live on another computer. Keep its
                        // destination in the source map without opening it.
                        self.notes.insert(format!("式内のリンク先: {url}#{key}"));
                        label.push_str(caption);
                        body = after;
                        if let Some(("proofmark", t)) = command(after.trim_start()) {
                            if let Some((mark, rest)) = group(t) {
                                if label_key(mark) {
                                    if mark != key {
                                        self.notes.insert(format!(
                                            "式内の表示番号 {mark} とリンク先 {key} は異なります"
                                        ));
                                    }
                                    label.push_str(mark);
                                    body = rest;
                                }
                            }
                        }
                        continue;
                    }
                }
                match cmd {
                    _ if self.macros.get(cmd).is_some_and(|(n, v)| {
                        *n == 0 && v.trim() == r"\reflectbox{$\rightsquigarrow$}"
                    }) =>
                    {
                        flush(&mut self.text, &mut label);
                        self.atom(" ⇜ ");
                        body = t;
                        continue;
                    }
                    _ if super::accent(cmd, t).is_some() => {
                        let (c, tail) = super::accent(cmd, t).unwrap();
                        label.push(c);
                        body = tail;
                        continue;
                    }
                    "textup" | "textnormal" | "textsl" | "textit" | "textbf" | "textsf"
                    | "textrm" | "texttt" | "textsc" | "emph" | "mbox" | "hbox" | "uline"
                    | "uwave" | "uuline"
                        if group(t).is_some() =>
                    {
                        let (inner, next) = group(t).unwrap();
                        flush(&mut self.text, &mut label);
                        self.math_label(inner, depth + 1)?;
                        body = next;
                        continue;
                    }
                    "color" if group(t).is_some() => {
                        body = group(t).unwrap().1.trim_start();
                        continue;
                    }
                    "em" | "small" | "scriptsize" | "footnotesize" | "bfseries" | "itshape"
                    | "normalfont" | "rmfamily" => {
                        body = t.trim_start();
                        continue;
                    }
                    "cn" if group(t)
                        .is_some_and(|(v, _)| v.bytes().all(|c| c.is_ascii_alphabetic())) =>
                    {
                        let (name, tail) = group(t).unwrap();
                        flush(&mut self.text, &mut label);
                        self.atom(&format!(r#" "\\{name}" "#));
                        body = tail;
                        continue;
                    }
                    "cite" if group(skip_option(t)).is_some() => {
                        let (key, tail) = group(skip_option(t)).unwrap();
                        let loc = option(t).map_or("", |p| p.0).replace(r"\S", "§");
                        let names = if let Some(values) = self.manual.labels(key) {
                            self.notes
                                .insert("数式内の引用を文献ラベルの固定値で表示".into());
                            values
                        } else {
                            self.notes.insert("数式内の引用を文献キーで表示".into());
                            key.to_owned()
                        };
                        let suffix = if loc.is_empty() {
                            String::new()
                        } else {
                            format!(", {loc}")
                        };
                        label.push_str(&format!("[{names}{suffix}]"));
                        body = tail;
                        continue;
                    }
                    "ref" if t.trim_start().strip_prefix('*').and_then(group).is_some() => {
                        let (key, tail) = group(&t.trim_start()[1..]).unwrap();
                        label.push_str(&self.math_number(key, numbering::MathLink::TextPlain));
                        body = tail;
                        continue;
                    }
                    "myref" | "autoref" | "eqref" | "ref" | "pageref" | "cref" | "Cref"
                        if group(t).is_some() =>
                    {
                        let (key, tail) = group(t).unwrap();
                        if cmd == "pageref" {
                            label.push_str(key);
                            self.notes.insert("式内のページ参照をラベル名で表示".into());
                        } else if cmd == "ref" {
                            label.push_str(&self.math_number(key, numbering::MathLink::TextRef));
                        } else {
                            label.push_str(&self.math_text_link(cmd, key));
                        }
                        body = tail;
                        continue;
                    }
                    "go" if group(t).and_then(|p| group(p.1)).is_some() => {
                        let (key, t) = group(t).unwrap();
                        let (text, t) = group(t).unwrap();
                        label.push_str(text);
                        body = t;
                        self.notes.insert(format!("式内のリンク先: {key}"));
                        continue;
                    }
                    "," => {
                        label.push(' ');
                        body = t;
                        continue;
                    }
                    " " => {
                        label.push(' ');
                        body = t;
                        continue;
                    }
                    "%" => {
                        flush(&mut self.text, &mut label);
                        self.atom(r#""%""#);
                        body = t;
                        continue;
                    }
                    "S" => {
                        label.push('§');
                        body = t;
                        continue;
                    }
                    _ if font(cmd).is_some() => {
                        body = t.trim_start();
                        continue;
                    }
                    _ => (),
                }
            }
            if let Some((left, inner, _, tail)) = math(body) {
                // amstext's \textdef@ passes the outer display style to
                // each embedded formula through \everymath. Starting a new
                // math list also suppresses the Ord–Op glue after the text.
                let isolate = display
                    && !label.is_empty()
                    && matches!(left, "$" | r"\(" | r"\begin{math}")
                    && command(inner.trim_start()).is_some_and(|(name, _)| {
                        const LARGE: &[&str] = &[
                            "sum",
                            "prod",
                            "coprod",
                            "int",
                            "intop",
                            "iint",
                            "iiint",
                            "iiiint",
                            "oint",
                            "bigcup",
                            "bigcap",
                            "bigvee",
                            "bigwedge",
                            "biguplus",
                            "bigoplus",
                            "bigotimes",
                            "bigodot",
                        ];
                        LARGE.contains(&name) && !self.macros.contains_key(name)
                    });
                flush(&mut self.text, &mut label);
                if isolate {
                    self.atom(" display(");
                }
                self.formula_body(inner, depth + 1, MathContext::Argument)?;
                if isolate {
                    self.atom(") ");
                }
                body = tail;
                continue;
            }
            let c = body.chars().next().unwrap();
            if (c == '_' || c == '^') && !label.is_empty() && !label.ends_with('\\') {
                if let Some((digits, after)) = number(&body[1..]) {
                    flush(&mut self.text, &mut label);
                    self.text.push(c);
                    self.text.push('{');
                    self.text.push_str(digits);
                    self.text.push('}');
                    body = after;
                    continue;
                }
            }
            if c == '\r' || c == '\n' {
                let next = body[c.len_utf8()..].trim_start();
                if !next.is_empty()
                    && !label.ends_with(jsclasses::japanese)
                    && !label.ends_with(' ')
                {
                    label.push(' ');
                }
                body = next;
                continue;
            }
            label.push(if c == '~' || c == '\t' { ' ' } else { c });
            body = &body[c.len_utf8()..];
        }
        flush(&mut self.text, &mut label);
        Ok(())
    }
}

#[test]
fn display_text_isolates_only_embedded_math_starting_with_a_large_operator() -> Result<()> {
    for (source, expected) in [
        (r"\[\text{for $x$ with $\sum_i x_i=1$}\]", 1),
        (r"\[\text{for \(\prod_i x_i\)}\]", 1),
        (r"\[\text{for $x+\sum_i x_i$}\]", 0),
        (r"\[\text{for }\sum_i x_i\]", 0),
        (r"$\text{for $\sum_i x_i$}$", 0),
        (r"\[a_\text{for $\sum_i x_i$}\]", 0),
        (r"\[a_{\text{for $\sum_i x_i$}}\]", 0),
        (r"\[\textstyle\text{for $\sum_i x_i$}\]", 0),
    ] {
        let (left, body, right, tail) = math(source).unwrap();
        assert!(tail.is_empty(), "{source}");
        let mut doc = Document::default();
        doc.formula(left, body, right)?;
        assert_eq!(
            doc.markers
                .iter()
                .filter(|v| v.trim() == "display(")
                .count(),
            expected,
            "{source}"
        );
    }
    Ok(())
}
