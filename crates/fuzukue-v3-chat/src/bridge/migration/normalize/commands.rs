//! Small declarative author commands. Read the call site's arguments and
//! expand only forms with a known visible result. No TeX engine, file I/O,
//! dynamic dispatch to arbitrary definitions, or host-language evaluation.
use super::*;

#[derive(Default)]
pub(super) struct Binding {
    definition: Option<(usize, String)>,
    default: Option<String>,
    alias: Option<String>,
    inline: bool,
}

fn literal_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 256
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || "@:.-_/".contains(c))
}

fn lookup(s: &str) -> Option<(&str, &str)> {
    let (name, tail) = s.split_once(r"\endcsname")?;
    let name = name.trim();
    literal_key(name).then_some((name, tail))
}

fn conditional<'s>(
    cmd: &str,
    t: &'s str,
    flags: &BTreeMap<String, bool>,
) -> Option<(&'s str, &'s str)> {
    if cmd == "if" {
        let t = t
            .trim_start()
            .strip_prefix(r"\relax")?
            .trim_start()
            .strip_prefix(r"\detokenize")?;
        let (value, t) = group(t)?;
        let t = t.trim_start().strip_prefix(r"\relax")?;
        let (yes, no, tail) = branch(t, flags)?;
        return Some((if value.is_empty() { yes } else { no }, tail));
    }
    let (a, t) = group(t)?;
    let (same, t) = match cmd {
        "ifstrequal" => {
            let (b, t) = group(t)?;
            (a == b, t)
        }
        "ifstrempty" => (a.is_empty(), t),
        "ifblank" => (a.trim().is_empty(), t),
        _ => return None,
    };
    let (yes, t) = group(t)?;
    let (no, tail) = group(t)?;
    Some((if same { yes } else { no }, tail))
}

impl Document {
    // Remember only definitions actually changed in this group. A large
    // preamble should not be copied at every nested scope.
    pub(super) fn record_binding(&mut self, name: &str) {
        let Some(scope) = self.scopes.last_mut() else {
            return;
        };
        if !scope.contains_key(name) {
            scope.insert(
                name.into(),
                Binding {
                    definition: self.macros.get(name).cloned(),
                    default: self.defaults.get(name).cloned(),
                    alias: self.aliases.get(name).cloned(),
                    inline: self.inline_definitions.contains(name),
                },
            );
        }
    }

    pub(super) fn restore_bindings(&mut self) {
        for (name, binding) in self.scopes.pop().unwrap_or_default() {
            self.macros.remove(&name);
            self.defaults.remove(&name);
            self.aliases.remove(&name);
            if let Some(value) = binding.definition {
                self.macros.insert(name.clone(), value);
            }
            if let Some(value) = binding.default {
                self.defaults.insert(name.clone(), value);
            }
            if let Some(value) = binding.alias {
                self.aliases.insert(name.clone(), value);
            }
            if !binding.inline {
                self.inline_definitions.remove(&name);
            }
        }
    }
    // Only expand zero-argument string constants. The result is still
    // checked by the consumer as a plain label or relative file name.
    pub(super) fn expanded_key(&self, key: &str) -> Option<String> {
        if key.len() > 512 || !key.contains('\\') {
            return None;
        }
        let mut rest = key;
        let mut expanded = String::new();
        while let Some((before, tail)) = rest.split_once('\\') {
            expanded.push_str(before);
            let (name, next) = command(&rest[rest.len() - tail.len() - 1..])?;
            let (arity, body) = self.macros.get(name)?;
            let value = body.trim();
            if *arity != 0 || !literal_key(value) {
                return None;
            }
            expanded.push_str(value);
            if expanded.len() > 512 {
                return None;
            }
            rest = next.strip_prefix("{}").unwrap_or(next).trim_start();
        }
        expanded.push_str(rest);
        literal_key(&expanded).then_some(expanded)
    }

    // \expandafter\def\csname family@key\endcsname{value} is a lookup
    // table when the key is wholly literal. A name containing another
    // control sequence must stay unresolved.
    pub(super) fn named_constant<'s>(&mut self, tail: &'s str) -> Option<&'s str> {
        let tail = tail
            .trim_start()
            .strip_prefix(r"\def")?
            .trim_start()
            .strip_prefix(r"\csname")?;
        let (key, tail) = lookup(tail)?;
        let (value, tail) = group(tail)?;
        if value.len() > 16384
            || self.named_values.len() >= 16384
            || value.contains('#') && !value.contains(r"\#")
        {
            return None;
        }
        self.named_values.insert(key.into(), value.into());
        Some(tail)
    }

    // Expand only plain string data inside a URL or file label. Never
    // interpret its text as markup. Each replacement is bounded.
    pub(super) fn literal_value(&self, value: &str) -> Option<String> {
        let mut text = value.to_owned();
        for _ in 0..8 {
            if text.len() > 16384 {
                return None;
            }
            let t = text.trim();
            let Some((cmd, rest)) = command(t) else {
                return Some(text);
            };
            if cmd == "csname" {
                let (name, after) = lookup(rest)?;
                if !after.trim().is_empty() {
                    return None;
                }
                text = self.named_values.get(name)?.clone();
                continue;
            }
            let (n, body) = self.macros.get(cmd)?;
            if *n > 4 || !body.trim_start().starts_with(r"\csname") && *n > 0 {
                return None;
            }
            let mut args = vec![];
            let mut after = rest;
            for _ in 0..*n {
                let (arg, t) = group(after)?;
                args.push(arg);
                after = t;
            }
            if !after.trim().is_empty() {
                return None;
            }
            text = environments::substitute(body, &args)?;
        }
        None
    }

    pub(super) fn reading_command<'s>(
        &mut self,
        cmd: &str,
        t: &'s str,
        depth: usize,
    ) -> Result<Option<&'s str>> {
        match cmd {
            "input" => {
                if let Some((name, after)) = group(t) {
                    let expanded = self.expanded_key(name);
                    let name = expanded.as_deref().unwrap_or(name).trim();
                    if !literal_key(name) {
                        return Ok(None);
                    }
                    let id = format!("input:{name}");
                    if let Some(text) = self.snippets.get(name).cloned() {
                        if self.expanding.insert(id.clone()) {
                            self.snippet_bytes += text.len();
                            ensure!(
                                self.snippet_bytes <= 4 * 1024 * 1024,
                                "TeX の入力展開は 4 MiB までです"
                            );
                            self.render(&text, depth + 1)?;
                            self.expanding.remove(&id);
                            return Ok(Some(after));
                        }
                    } else {
                        self.requested_inputs.insert(name.to_owned());
                    }
                    self.unresolved(&format!("\\input{{{name}}}"));
                    return Ok(Some(after));
                }
            }
            "let" => {
                if let Some((name, rest)) = command(t.trim_start()) {
                    if let Some((target, after)) =
                        command(rest.trim_start().trim_start_matches('=').trim_start())
                    {
                        if let Some(def) = self.macros.get(target).cloned() {
                            self.record_binding(name);
                            self.macros.insert(name.into(), def);
                            self.aliases.remove(name);
                            if let Some(default) = self.defaults.get(target).cloned() {
                                self.defaults.insert(name.into(), default);
                            } else {
                                self.defaults.remove(name);
                            }
                            return Ok(Some(after));
                        }
                    }
                }
            }
            "if" | "ifstrequal" | "ifstrempty" | "ifblank" if !self.macros.contains_key(cmd) => {
                if let Some((visible, tail)) = conditional(cmd, t, &self.switches) {
                    self.render(visible, depth + 1)?;
                    return Ok(Some(tail));
                }
            }
            "csname" => {
                if let Some((name, tail)) = lookup(t) {
                    if let Some(text) = self.named_values.get(name).cloned() {
                        let key = format!("csname:{name}");
                        if self.expanding.insert(key.clone()) {
                            self.render(&text, depth + 1)?;
                            self.expanding.remove(&key);
                            return Ok(Some(tail));
                        }
                    }
                }
            }
            "textattachfile" | "hypertarget" => {
                if let Some(((key, _), (body, after))) =
                    group(skip_option(t)).and_then(|pair| Some((pair, group(pair.1)?)))
                {
                    if cmd == "hypertarget" {
                        self.page_anchor(key);
                    } else {
                        self.attachment_note(key);
                    }
                    self.render(body, depth + 1)?;
                    return Ok(Some(after));
                }
            }
            "nopagebreak" => return Ok(Some(skip_option(t))),
            "bookmarksetup" | "bookmark" | "hypersetup" => {
                if let Some((_, after)) = group(skip_option(t)) {
                    self.notes
                        .insert("しおりとリンクの装飾は見出しから再構成".into());
                    return Ok(Some(after));
                }
            }
            "index" if option(t).is_some() => {
                if let Some((entry, after)) = group(skip_option(t)) {
                    self.notes.insert(format!("索引項目: {entry}"));
                    return Ok(Some(after));
                }
            }
            _ => (),
        }
        Ok(None)
    }

    fn attachment_note(&mut self, key: &str) {
        let path = self.literal_value(key).unwrap_or_else(|| key.to_string());
        let item = format!("添付ファイルは参照元に保持: {path}");
        self.notes.insert(item);
    }

    pub(super) fn reading_wrapper(
        &mut self,
        body: &str,
        args: &[&str],
        depth: usize,
    ) -> Result<bool> {
        let body = body.trim();
        // Include visible attachment labels, without creating or executing
        // the \edef chain used by attachfile2 to encode the filename.
        if body.contains(r"\noexpand\textattachfile") && body.contains(r"\edef") {
            let path = body
                .split_once(r"\edef")
                .and_then(|(_, s)| command(s.trim_start()))
                .and_then(|(_, s)| group(s))
                .and_then(|(s, _)| environments::substitute(s, args));
            let visible = body
                .rsplit_once(r"\attachmentcommand")
                .and_then(|(_, s)| group(s))
                .and_then(|(s, _)| environments::substitute(s, args));
            if let (Some(path), Some(label)) = (path, visible) {
                self.attachment_note(&path);
                self.render(&label, depth + 1)?;
                return Ok(true);
            }
        }
        if self.layout.js.is_none() && !self.slides {
            return Ok(false);
        }
        if args.len() == 3 && body.contains(r"\@startsection") && body.contains("#3") {
            let Some((_, start)) = body.split_once(r"\@startsection") else {
                return Ok(false);
            };
            let mut t = start;
            for _ in 0..6 {
                let Some((_, tail)) = group(t) else {
                    return Ok(false);
                };
                t = tail;
            }
            if let Some((title, _)) = t.trim_start().strip_prefix('*').and_then(group) {
                if let Some((key, tail)) = command(title.trim()) {
                    if let Some((3, bookmark)) = self.macros.get(key) {
                        if bookmark.contains(r"\bookmark") && tail.trim_end().ends_with("#3") {
                            if let Some(label) = bookmark
                                .split_once(r"\label")
                                .and_then(|(_, t)| group(t))
                                .and_then(|(s, _)| environments::substitute(s, args))
                            {
                                self.paragraph();
                                self.page_anchor(&label);
                            }
                            self.paragraph();
                            let depth_name = match args[0].trim() {
                                "0" | "1" => "section",
                                "2" => "subsection",
                                _ => "subsubsection",
                            };
                            self.emit(format!("\\{depth_name}_title["));
                            self.render_title(args[2], depth + 1)?;
                            self.emit("]");
                            self.paragraph();
                            return Ok(true);
                        }
                    }
                }
            }
        }
        if let Some(s) = body.strip_prefix(r"\csname") {
            if let Some(expanded) = environments::substitute(s, args) {
                if let Some((key, "")) = lookup(&expanded) {
                    if let Some(value) = self.named_values.get(key).cloned() {
                        self.render(&value, depth + 1)?;
                        return Ok(true);
                    }
                }
            }
            return Ok(false);
        }
        if body.is_empty() {
            return Ok(true);
        }
        let visible = [
            r"\input{",
            r"\hyperref[",
            r"\phantomsection",
            r"\subsection",
            r"\subsubsection",
            r"\pdfbookmark",
            r"\textattachfile",
            r"\nolinkurl",
            r"\href{",
            r"\needspace",
            r"\Needspace",
            r"\ifstrequal",
            r"\index[",
            r"\if\relax\detokenize",
        ]
        .iter()
        .any(|name| body.contains(name));
        let forwards = command(body).is_some_and(|(name, _)| {
            self.macros.contains_key(name) && !self.expanding.contains(name)
        });
        if !(visible || forwards)
            || body.len() > 8192
            || [
                r"\edef",
                r"\gdef",
                r"\newcommand",
                r"\renewcommand",
                r"\includegraphics",
                r"\begin{minipage}",
                r"\makebox",
                r"\begin{tikzpicture}",
                r"\pageref",
                r"\eqref",
                r"\parbox",
            ]
            .iter()
            .any(|k| body.contains(k))
        {
            return Ok(false);
        }
        let Some(expanded) = environments::substitute(body, args) else {
            return Ok(false);
        };
        self.render(&expanded, depth + 1)?;
        Ok(true)
    }
}
