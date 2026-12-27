//! Small declarative author commands. Read the call site's arguments and
//! expand only forms with a known visible result. No TeX engine, file I/O,
//! dynamic dispatch to arbitrary definitions, or host-language evaluation.
use super::*;

#[derive(Default)]
pub(super) struct Binding {
    definition: Option<(usize, String)>,
    default: Option<String>,
    alias: Option<String>,
    theorem: Option<String>,
    inline: bool,
    constant: Option<String>,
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
                    theorem: self.theorem_switches.get(name).cloned(),
                    inline: self.inline_definitions.contains(name),
                    constant: self.named_values.get(name).cloned(),
                },
            );
        }
    }

    pub(super) fn restore_bindings(&mut self) {
        for (name, binding) in self.scopes.pop().unwrap_or_default() {
            self.named_values.remove(&name);
            if let Some(value) = binding.constant {
                self.named_values.insert(name.clone(), value);
            }
            self.macros.remove(&name);
            self.defaults.remove(&name);
            self.aliases.remove(&name);
            self.theorem_switches.remove(&name);
            if let Some(value) = binding.theorem {
                self.theorem_switches.insert(name.clone(), value);
            }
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
        let (key, value, tail) = assignment(tail)?;
        self.store_constant(key, value)?;
        Some(tail)
    }

    fn named_value(&self, key: &str) -> Option<&str> {
        self.named_values
            .get(key)
            .or_else(|| {
                let (0, body) = self.macros.get(key)? else {
                    return None;
                };
                Some(body)
            })
            .map(String::as_str)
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
                text = self.named_value(name)?.to_owned();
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

    /// Only expand explicit filename components whose values are already
    /// known at this point in the document. The resulting name goes through
    /// the same project lookup as a direct invocation.
    pub(super) fn resource_path(&self, raw: &str) -> Option<String> {
        let mut buf = String::new();
        let mut rest = raw.trim();
        for _ in 0..16 {
            if buf.len() + rest.len() > 1024 {
                return None;
            }
            let Some(at) = rest.find('\\') else {
                buf.push_str(rest);
                return (!buf.contains(['{', '}', '#', '%', '\n', '\r', '\0'])).then_some(buf);
            };
            buf.push_str(&rest[..at]);
            let token = &rest[at..];
            let (cmd, mut tail) = command(token)?;
            if cmd == "detokenize" {
                let (name, after) = group(tail)?;
                if name.contains('\\') {
                    return None;
                }
                buf.push_str(name);
                rest = after;
                continue;
            }
            if cmd == "csname" {
                tail = lookup(tail)?.1;
            } else {
                let (count, _) = self.macros.get(cmd)?;
                for _ in 0..*count {
                    tail = group(tail)?.1;
                }
            }
            let value = self.literal_value(&token[..token.len() - tail.len()])?;
            if value.contains('\\') {
                return None;
            }
            buf.push_str(value.trim());
            rest = tail.strip_prefix("{}").unwrap_or(tail);
        }
        None
    }

    // A conditional branch may start with a scoped font or colour
    // declaration. Feed it through the same style reader as a direct
    // group so the branch text, including formulas, inherits the face.
    pub(super) fn render_choice(&mut self, part: &str, depth: usize) -> Result<()> {
        let decorated = command(part.trim_start()).is_some_and(|(cmd, _)| {
            matches!(cmd, "color" | "bfseries" | "gtfamily" | "fontsize") || font(cmd).is_some()
        });
        if decorated
            && !part.contains(r"\par")
            && !part.contains(r"\begin")
            && !part.contains("\n\n")
            && !part.contains(r"\def")
        {
            self.render(&format!("{{{part}}}"), depth)
        } else {
            self.render(part, depth)
        }
    }

    // A local \let can switch back to the plain italic definition
    // for bibliography titles. Inspect the binding at the use site.
    pub(super) fn slide_emphasis_color(&self) -> Option<[u8; 3]> {
        let (1, body) = self.macros.get("emph")? else {
            return None;
        };
        let mut rest = group(body.trim())
            .filter(|(_, rest)| rest.trim().is_empty())
            .map_or(body.trim(), |(inner, _)| inner.trim());
        let mut ink = None;
        while let Some((cmd, t)) = command(rest) {
            match cmd {
                "itshape" | "slshape" | "em" => rest = t.trim_start(),
                "color" => {
                    let (color, t) =
                        super::theme::color_argument(&self.text[..self.preamble_end], t)?;
                    ink = color;
                    rest = t.trim_start();
                }
                _ => return None,
            }
        }
        (rest == "#1").then_some(ink).flatten()
    }

    pub(super) fn reading_command<'s>(
        &mut self,
        cmd: &str,
        t: &'s str,
        depth: usize,
    ) -> Result<Option<&'s str>> {
        match cmd {
            "ifx" | "ifnum" if !self.macros.contains_key(cmd) => {
                if let Some((part, after)) = self.compare(cmd, t) {
                    self.render_choice(part, depth + 1)?;
                    return Ok(Some(after));
                }
            }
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
                            self.named_values.remove(name);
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
                    self.render_choice(visible, depth + 1)?;
                    return Ok(Some(tail));
                }
            }
            "csname" => {
                if let Some((name, tail)) = lookup(t) {
                    if let Some(text) = self.named_value(name).map(str::to_owned) {
                        let key = format!("csname:{name}");
                        if self.expanding.insert(key.clone()) {
                            self.render(&text, depth + 1)?;
                            self.expanding.remove(&key);
                            return Ok(Some(tail));
                        }
                    }
                }
            }
            "attachfile" => {
                if let Some((key, after)) = group(skip_option(t)) {
                    let path = self.attachment_note(key);
                    self.plain_or_literal(path.rsplit('/').next().unwrap_or(&path));
                    return Ok(Some(after));
                }
            }
            "textattachfile" | "hypertarget" => {
                if let Some(((key, _), (body, after))) =
                    group(skip_option(t)).and_then(|pair| Some((pair, group(pair.1)?)))
                {
                    if cmd == "hypertarget" {
                        if !self.slides || self.inside_frame() {
                            self.link_target(key, None);
                        }
                    } else {
                        self.attachment_note(key);
                    }
                    self.render(body, depth + 1)?;
                    return Ok(Some(after));
                }
            }
            "protected@write" if t.trim_start().starts_with(r"\@auxout") => {
                if let Some((content, tail)) = t
                    .trim_start()
                    .strip_prefix(r"\@auxout")
                    .and_then(group)
                    .and_then(|(_, s)| group(s))
                {
                    self.notes.insert(format!(
                        "補助ファイルへの記録: {}",
                        content.chars().take(240).collect::<String>()
                    ));
                    return Ok(Some(tail));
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

    fn attachment_note(&mut self, key: &str) -> String {
        if let Some(path) = self.resource_path(key).filter(|p| !p.is_empty()) {
            self.attachments.insert(path.clone());
            self.notes.insert(format!(
                "添付ファイルは表示名のみ変換。PDF には未埋め込み: {path}"
            ));
            path
        } else {
            self.notes.insert(format!(
                "添付ファイルのパスが未確定。PDF には未埋め込み: {key}"
            ));
            key.to_owned()
        }
    }

    // \renewcommand{\the<counter>}{<identifier>} followed by a
    // matching step and label. The number is stored once at the anchor;
    // all references, including earlier ones, read the edited identifier.
    fn fixed_anchor(&mut self, expanded: &str) -> bool {
        let grouped = expanded.strip_prefix(r"\begingroup");
        let Some(decl) = declaration(grouped.unwrap_or(expanded).trim_start()) else {
            return false;
        };
        let Some(("refstepcounter", args)) = command(decl.tail.trim_start()) else {
            return false;
        };
        let Some((counter, t)) = group(args) else {
            return false;
        };
        if decl.cmd != "renewcommand"
            || decl.count != 0
            || !literal_key(counter)
            || decl.name.strip_prefix("the") != Some(counter)
        {
            return false;
        }
        let Some((key, end)) = t
            .trim_start()
            .strip_prefix(r"\label")
            .and_then(|t| group(skip_option(t)))
        else {
            return false;
        };
        let Some(number) = self.literal_value(decl.body).filter(|v| literal_key(v)) else {
            return false;
        };
        let close = if grouped.is_some() { r"\endgroup" } else { "" };
        if end.trim() != close || !self.named_anchor(key, Some(&number)) {
            return false;
        }
        if grouped.is_none() {
            self.define(&decl);
        }
        self.counter("refstepcounter", args);
        true
    }

    // Snapshot an author's literal counter at this call site. Deferring
    // the lookup would make all references point to the final result.
    // Unknown or computed counters remain visible as unresolved input.
    pub(super) fn snapshot(&mut self, expanded: &str) -> bool {
        let Some((op, tail)) = command(expanded) else {
            return false;
        };
        if !matches!(op, "xdef" | "edef" | "gdef") {
            return false;
        }
        let Some((name, t)) = command(tail.trim_start()) else {
            return false;
        };
        let Some((body, tail)) = group(t) else {
            return false;
        };
        if name.len() > 96
            || name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphabetic() || b == b'@')
            || !tail.trim().is_empty()
        {
            return false;
        }
        let value = if op == "gdef" {
            if body.len() > 1024 || body.contains(['\\', '#', '%']) {
                return false;
            }
            body.to_owned()
        } else {
            let Some((key, "")) = body.trim().strip_prefix(r"\csname").and_then(lookup) else {
                return false;
            };
            if !key.strip_prefix("the").is_some_and(literal_key) {
                return false;
            }
            let Some(value) = self
                .named_value(key)
                .and_then(|v| self.literal_value(v))
                .filter(|v| literal_key(v))
            else {
                return false;
            };
            value
        };
        if op == "edef" {
            self.record_binding(name);
        } else {
            for scope in &mut self.scopes {
                scope.remove(name);
            }
        }
        self.named_values.remove(name);
        self.macros.insert(name.into(), (0, value));
        self.aliases.remove(name);
        self.defaults.remove(name);
        true
    }

    pub(super) fn reading_wrapper(
        &mut self,
        cmd: &str,
        body: &str,
        args: &[&str],
        depth: usize,
    ) -> Result<bool> {
        let body = body.trim();
        if [r"\xdef", r"\edef", r"\gdef"]
            .iter()
            .any(|op| body.starts_with(op))
        {
            if let Some(expanded) = environments::substitute(body, args) {
                if self.snapshot(&expanded) {
                    return Ok(true);
                }
            }
        }
        if body.contains(r"\refstepcounter{")
            && (body.starts_with(r"\begingroup") || body.starts_with(r"\renewcommand"))
        {
            if let Some(expanded) = environments::substitute(body, args) {
                if self.fixed_anchor(&expanded) {
                    return Ok(true);
                }
            }
        }
        if let [title, expression, locator] = args {
            if let Some(command) = self
                .layout
                .js
                .as_ref()
                .and_then(|_| jsclasses::formula_entry(body))
            {
                self.paragraph();
                let name = self.index_style(cmd, command);
                self.emit(name);
                self.emit("[");
                self.render_title(title, depth + 1)?;
                self.emit("][");
                self.text.push('$');
                self.math_text(expression, 0)?;
                self.text.push('$');
                self.emit("][");
                self.render_title(locator, depth + 1)?;
                self.emit("]");
                self.paragraph();
                return Ok(true);
            }
        }
        if command(body)
            .is_some_and(|(name, _)| matches!(name, "includegraphics" | "lstinputlisting"))
        {
            if let Some(expanded) = environments::substitute(body, args) {
                if command(&expanded)
                    .and_then(|(_, t)| group(skip_option(t)))
                    .is_some_and(|(_, tail)| tail.trim().is_empty())
                {
                    self.render(&expanded, depth + 1)?;
                    return Ok(true);
                }
            }
        }
        // Some lecture handouts use LuaTeX's PDF primitive for a local
        // file and a page fragment. Keep its visible title and record the
        // destination without turning file actions into active PDF links.
        if args.len() == 3
            && body.contains(r"\pdfextension startlink")
            && body.contains(r"/URI(file://\detokenize{#1}")
            && body.contains(r"\detokenize{#2})")
            && body.contains(r"#3\pdfextension endlink")
        {
            let file = self
                .literal_value(args[0])
                .unwrap_or_else(|| args[0].into());
            self.notes.insert(format!(
                "ローカル資料へのリンクは移行記録に保持: {file}#{}",
                args[1]
            ));
            self.render_title(args[2], depth + 1)?;
            return Ok(true);
        }
        // An explicit printed counter is local to the same group as
        // the author's \renewcommand. Never evaluate its body.
        if body.starts_with(r"\renewcommand") && body.contains(r"\the") {
            if let Some(expanded) = environments::substitute(body, args) {
                if let Some(decl) = declaration(&expanded) {
                    if decl.name.strip_prefix("the").is_some_and(literal_key)
                        && decl.count == 0
                        && decl.tail.trim().is_empty()
                        && literal_key(decl.body)
                    {
                        self.define(&decl);
                        return Ok(true);
                    }
                }
            }
        }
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
        if args.len() == 1 && body == r"\mbox{#1}\allowbreak" {
            self.render(args[0], depth + 1)?;
            self.emit(r"\allowbreak()");
            return Ok(true);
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
                    if let Some(value) = self.named_value(key).map(str::to_owned) {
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
        // A counted heading may also contain a PDF bookmark, a page link
        // or a write to the auxiliary file. Its wrapper owns the label and
        // counter. Rendering the individual children would orphan both.
        if body.contains(r"\refstepcounter{") && body.contains(r"\label{#1}") {
            return Ok(false);
        }
        let visible = [
            r"\input{",
            r"\hyperref[",
            r"\protected@write",
            r"\ifx",
            r"\ifnum",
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
        let plain =
            !body.contains(['\\', '$', '%', '{', '}', '&', '~', '^', '_']) && body.len() <= 1024;
        if !(visible || forwards || plain)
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

// An author can define a property table with a parameterized key and then
// read a font or a short value from it. Accept just one literal assignment.
// No TeX expansion, external files or code execution are needed.
fn assignment(tail: &str) -> Option<(&str, &str, &str)> {
    let tail = tail
        .trim_start()
        .strip_prefix(r"\def")?
        .trim_start()
        .strip_prefix(r"\csname")?;
    let (key, tail) = lookup(tail)?;
    let (value, tail) = group(tail)?;
    if value.len() > 16384 || value.contains('#') && !value.contains(r"\#") {
        return None;
    }
    Some((key, value, tail))
}

fn whole_font(s: &str) -> Option<(f64, Option<f64>)> {
    let rest = s.trim().strip_prefix(r"\fontsize")?;
    let (size, rest) = group(rest)?;
    let (lead, rest) = group(rest)?;
    if rest.trim() != r"\selectfont" {
        return None;
    }
    let number = |v: &str| {
        v.trim()
            .trim_end_matches("pt")
            .parse::<f64>()
            .ok()
            .filter(|v| (1.0..=80.).contains(v))
    };
    Some((number(size)?, number(lead)))
}

impl Document {
    fn store_constant(&mut self, name: &str, value: &str) -> Option<()> {
        if self.named_values.len() >= 16384 {
            return None;
        }
        self.record_binding(name);
        // A literal \csname binding and a normal control word share one
        // definition. A local assignment must hide the old one until }.
        self.macros.remove(name);
        self.aliases.remove(name);
        self.defaults.remove(name);
        self.named_values.insert(name.into(), value.into());
        Some(())
    }

    // Resolve a single, delimited call. In particular, the argument to a
    // setter may not contain another setter that changes subsequent text.
    fn property_call<'s>(&self, cmd: &str, t: &'s str, start: &str) -> Option<(String, &'s str)> {
        let (arity, body) = self.macros.get(cmd)?;
        if *arity > 4 || self.defaults.contains_key(cmd) || !body.trim_start().starts_with(start) {
            return None;
        }
        let mut args = Vec::new();
        let mut tail = t;
        for _ in 0..*arity {
            let (arg, t) = group(tail)?;
            args.push(arg);
            tail = t;
        }
        Some((environments::substitute(body.trim(), &args)?, tail))
    }

    pub(super) fn set_property<'s>(&mut self, cmd: &str, t: &'s str) -> Option<&'s str> {
        let (expanded, after) = self.property_call(cmd, t, r"\expandafter")?;
        let (key, value, "") = assignment(expanded.strip_prefix(r"\expandafter")?)? else {
            return None;
        };
        self.store_constant(key, value)?;
        Some(after)
    }

    pub(super) fn leading_font<'s>(
        &self,
        cmd: &str,
        t: &'s str,
    ) -> Option<(f64, Option<f64>, &'s str)> {
        if let Some((expanded, after)) = self.property_call(cmd, t, r"\csname") {
            let (key, "") = lookup(expanded.strip_prefix(r"\csname")?)? else {
                return None;
            };
            let (size, lead) = whole_font(self.named_value(key)?)?;
            return Some((size, lead, after));
        }
        let (expanded, after) = self.property_call(cmd, t, r"\fontsize")?;
        let (size, lead) = whole_font(&expanded)?;
        Some((size, lead, after))
    }

    fn constant<'s>(&self, tail: &'s str) -> Option<(&str, &'s str)> {
        let (cmd, tail) = command(tail.trim_start())?;
        let (0, text) = self.macros.get(cmd)? else {
            return None;
        };
        (text.len() <= 512 && !text.contains(['\\', '#', '%'])).then_some((text, tail))
    }
    fn integer<'s>(&self, tail: &'s str) -> Option<(i32, &'s str)> {
        let s = tail.trim_start();
        if let Some((v, rest)) = self.constant(s) {
            return Some((v.trim().parse().ok()?, rest));
        }
        let digits = s
            .trim_start_matches(['+', '-'])
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        if digits == 0 || digits > 10 {
            return None;
        }
        let end = digits + usize::from(s.starts_with(['+', '-']));
        Some((s[..end].parse().ok()?, &s[end..]))
    }

    fn compare<'s>(&self, cmd: &str, tail: &'s str) -> Option<(&'s str, &'s str)> {
        let (take, tail) = match cmd {
            "ifx" => {
                let (a, t) = self.constant(tail)?;
                let (b, t) = self.constant(t)?;
                (a == b, t)
            }
            "ifnum" => {
                let (a, t) = self.integer(tail)?;
                let t = t.trim_start();
                let op = *t.as_bytes().first()?;
                if !matches!(op, b'=' | b'<' | b'>') {
                    return None;
                }
                let (b, t) = self.integer(&t[1..])?;
                let cmp = match op {
                    b'=' => a == b,
                    b'<' => a < b,
                    _ => a > b,
                };
                (cmp, t.trim_start().strip_prefix(r"\relax").unwrap_or(t))
            }
            _ => return None,
        };
        let (yes, no, t) = branch(tail, &self.switches)?;
        let selected = if take { yes } else { no };
        Some((jsclasses::after_control_word(selected), t))
    }
}
