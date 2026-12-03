//! Resolution of definitions that live in other files of a project.
//!
//! The core never touches the file system: the host implements [`FileProvider`]
//! and receives the definitions of every reachable file as one source string
//! (see [`resolve_preamble`]). A failure to read anything only drops that file
//! and adds a [`PreambleDiagnostic`]; resolution never fails as a whole.
//!
//! Paths are workspace-relative, `/`-separated and normalised; `..` may not
//! leave the workspace. A file is looked up relative to the including file, then
//! to the project root (the directory of the `\documentclass` file), then to the
//! workspace root. Files that are `\input` by a parent are resolved backwards:
//! the parent's definitions come first, up to the point of the `\input`.

use std::{collections::HashSet, rc::Rc};

use crate::{SourceRange, Token, TokenKind};

/// Host access to the project's files. All paths are workspace-relative.
pub trait FileProvider {
    /// The UTF-8 text of a regular file (symbolic links are not followed), or
    /// `None` if it is missing, unreadable or not valid UTF-8. A host with open
    /// editor buffers should return the buffer instead of the disk contents.
    fn read(&self, path: &str) -> Option<String>;
    /// Paths of the workspace's `.tex` files, used to find the parent of a
    /// part file. An empty list disables the search for parents.
    fn tex_files(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Resource limits for one resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Nesting of `\input` (and of parent files).
    pub max_depth: usize,
    /// Files read per resolution, including files read to find parents.
    pub max_files: usize,
    /// A larger file is not read.
    pub max_file_bytes: usize,
    /// Files examined while looking for the parent of a part file.
    pub max_index_files: usize,
    /// Definitions emitted per resolution.
    pub max_definitions: usize,
    /// Bytes of definitions emitted per resolution.
    pub max_output_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_depth: 8,
            max_files: 32,
            max_file_bytes: 512 * 1024,
            max_index_files: 2_000,
            max_definitions: 4_096,
            max_output_bytes: 2 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreambleProblem {
    /// The file named by `\input` or `\include` was not found.
    NotFound,
    /// The file is larger than [`Limits::max_file_bytes`].
    TooLarge,
    /// The file is already being included.
    Cycle,
    /// Nesting is deeper than [`Limits::max_depth`].
    TooDeep,
    /// [`Limits::max_files`], [`Limits::max_definitions`] or
    /// [`Limits::max_output_bytes`] was reached.
    LimitReached,
    /// Several parents (equally near) include this file; none was used.
    AmbiguousParent,
}

/// Something that could not be followed. The preamble is still usable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreambleDiagnostic {
    /// File containing the command, or the file being resolved for a parent problem.
    pub file: String,
    /// The command in that file, when there is one.
    pub range: SourceRange,
    /// The name as written in the source.
    pub target: String,
    pub problem: PreambleProblem,
}

/// Definitions gathered from other files, in the order TeX would read them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preamble {
    /// Definition statements only; hand it to the layout as a prelude.
    pub source: String,
    /// Files whose contents were used, in reading order.
    pub files: Vec<String>,
    pub diagnostics: Vec<PreambleDiagnostic>,
}

/// Definitions visible at byte `before` of `source` (the buffer of `file`) that
/// come from other files: the parents' definitions before the `\input` of this
/// file, then the files this file includes before `before`. Definitions written
/// in `file` itself are not repeated.
pub fn resolve_preamble(
    provider: &dyn FileProvider,
    file: &str,
    source: &str,
    before: usize,
    limits: &Limits,
) -> Preamble {
    let mut run = Run {
        provider,
        limits: *limits,
        reads: 0,
        out: Preamble::default(),
        definitions: 0,
        full: false,
        index: None,
    };
    let file = match normalize(file) {
        Some(file) => file,
        None => return run.out,
    };
    let items = scan(source);
    let project_root = run.find_root(&file, &items);
    let mut stack = vec![file.clone()];
    let parents = run.parent_chain(&file, &items);
    for parent in parents {
        run.gather(
            &parent.path,
            &parent.text,
            parent.stop,
            true,
            &project_root,
            &mut stack,
        );
    }
    run.gather(&file, source, before, false, &project_root, &mut stack);
    run.out
}

struct Run<'p> {
    provider: &'p dyn FileProvider,
    limits: Limits,
    reads: usize,
    out: Preamble,
    definitions: usize,
    full: bool,
    index: Option<Rc<Vec<(String, Vec<Item>)>>>,
}

struct Parent {
    path: String,
    text: String,
    /// Byte offset of the `\input` of the child; definitions stop there.
    stop: usize,
}

impl Run<'_> {
    fn note(&mut self, file: &str, range: SourceRange, target: &str, problem: PreambleProblem) {
        self.out.diagnostics.push(PreambleDiagnostic {
            file: file.to_owned(),
            range,
            target: target.to_owned(),
            problem,
        });
    }

    fn read(&mut self, path: &str) -> Option<String> {
        if self.reads >= self.limits.max_files {
            return None;
        }
        self.reads += 1;
        let text = self.provider.read(path)?;
        (text.len() <= self.limits.max_file_bytes).then_some(text)
    }

    /// The directory that relative `\input`s fall back to: the directory of the
    /// nearest ancestor that has `\documentclass`, else of the file itself.
    fn find_root(&mut self, file: &str, items: &[Item]) -> String {
        if items.iter().any(|i| matches!(i.kind, ItemKind::DocClass)) {
            return dir(file).to_owned();
        }
        let index = self.index();
        let mut seen = HashSet::from([file.to_owned()]);
        let mut current = file.to_owned();
        for _ in 0..self.limits.max_depth {
            let Ok(Some(((path, items), _))) = best_parent(&current, &index) else {
                break;
            };
            if !seen.insert(path.clone()) {
                break;
            }
            if items.iter().any(|i| matches!(i.kind, ItemKind::DocClass)) {
                return dir(path).to_owned();
            }
            current = path.clone();
        }
        dir(file).to_owned()
    }

    /// The scanned `.tex` files of the workspace, built on first use.
    fn index(&mut self) -> Rc<Vec<(String, Vec<Item>)>> {
        if let Some(index) = &self.index {
            return Rc::clone(index);
        }
        let mut files = Vec::new();
        let mut listed: Vec<String> = self
            .provider
            .tex_files()
            .into_iter()
            .filter_map(|p| normalize(&p))
            .collect();
        listed.sort();
        listed.dedup();
        if listed.len() > self.limits.max_index_files {
            listed.truncate(self.limits.max_index_files);
            self.note(
                "",
                SourceRange::new(0, 0),
                "",
                PreambleProblem::LimitReached,
            );
        }
        let mut bytes = 0usize;
        for path in listed {
            let Some(text) = self.provider.read(&path) else {
                continue;
            };
            bytes += text.len();
            if text.len() > self.limits.max_file_bytes || bytes > 64 * 1024 * 1024 {
                continue;
            }
            files.push((path, scan(&text)));
        }
        let index = Rc::new(files);
        self.index = Some(Rc::clone(&index));
        index
    }

    /// Ancestors of a part file, outermost first.
    fn parent_chain(&mut self, file: &str, items: &[Item]) -> Vec<Parent> {
        let mut chain = Vec::new();
        if items.iter().any(|i| matches!(i.kind, ItemKind::DocClass)) {
            return chain;
        }
        let index = self.index();
        let mut current = file.to_owned();
        let mut seen = HashSet::from([current.clone()]);
        for _ in 0..self.limits.max_depth {
            let found = match best_parent(&current, &index) {
                Ok(found) => found,
                Err(()) => {
                    self.note(
                        &current,
                        SourceRange::new(0, 0),
                        &current.clone(),
                        PreambleProblem::AmbiguousParent,
                    );
                    break;
                }
            };
            let Some(((path, items), stop)) = found else {
                break;
            };
            let (path, items) = (path.clone(), items);
            if !seen.insert(path.clone()) {
                break;
            }
            let is_root = items.iter().any(|i| matches!(i.kind, ItemKind::DocClass));
            let Some(text) = self.read(&path) else {
                break;
            };
            current = path.clone();
            chain.push(Parent { path, text, stop });
            if is_root {
                break;
            }
        }
        chain.reverse();
        chain
    }

    /// Append the definitions of `text` before `stop`, following includes.
    fn gather(
        &mut self,
        path: &str,
        text: &str,
        stop: usize,
        own: bool,
        root: &str,
        stack: &mut Vec<String>,
    ) {
        if own && !self.out.files.iter().any(|f| f == path) {
            self.out.files.push(path.to_owned());
        }
        if own {
            stack.push(path.to_owned());
        }
        for item in scan(text) {
            if item.range.end > stop || self.full {
                break;
            }
            match item.kind {
                ItemKind::Def => {
                    if own {
                        self.emit(path, &item.range, text);
                    }
                }
                ItemKind::Input(ref names) | ItemKind::Package(ref names) => {
                    let package = matches!(item.kind, ItemKind::Package(_));
                    for name in names {
                        self.include(path, &item.range, name, package, root, stack);
                    }
                }
                ItemKind::DocClass => {}
            }
        }
        if own {
            stack.pop();
        }
    }

    fn emit(&mut self, path: &str, range: &SourceRange, text: &str) {
        let Some(slice) = range.slice(text) else {
            return;
        };
        if self.definitions >= self.limits.max_definitions
            || self.out.source.len() + slice.len() + 1 > self.limits.max_output_bytes
        {
            if !self.full {
                self.full = true;
                self.note(path, *range, "", PreambleProblem::LimitReached);
            }
            return;
        }
        self.definitions += 1;
        self.out.source.push_str(slice);
        self.out.source.push('\n');
    }

    fn include(
        &mut self,
        from: &str,
        range: &SourceRange,
        name: &str,
        package: bool,
        root: &str,
        stack: &mut Vec<String>,
    ) {
        let candidates = candidates(dir(from), root, name, package);
        if candidates.is_empty() {
            if !package {
                self.note(from, *range, name, PreambleProblem::NotFound);
            }
            return;
        }
        if stack.len() > self.limits.max_depth {
            self.note(from, *range, name, PreambleProblem::TooDeep);
            return;
        }
        for path in candidates {
            if stack.contains(&path) {
                self.note(from, *range, name, PreambleProblem::Cycle);
                return;
            }
            if self.reads >= self.limits.max_files {
                self.note(from, *range, name, PreambleProblem::LimitReached);
                return;
            }
            self.reads += 1;
            let Some(text) = self.provider.read(&path) else {
                continue;
            };
            if text.len() > self.limits.max_file_bytes {
                self.note(from, *range, name, PreambleProblem::TooLarge);
                return;
            }
            self.gather(&path, &text, usize::MAX, true, root, stack);
            return;
        }
        // Packages without a local file are standard ones; the host knows them.
        if !package {
            self.note(from, *range, name, PreambleProblem::NotFound);
        }
    }
}

/// The nearest parent that includes `file`, with the offset of its `\input`.
/// `Err` means several parents tie. Parents with `\documentclass` win.
#[allow(clippy::type_complexity)]
fn best_parent<'a>(
    file: &str,
    index: &'a [(String, Vec<Item>)],
) -> Result<Option<(&'a (String, Vec<Item>), usize)>, ()> {
    let mut found: Vec<(&(String, Vec<Item>), usize)> = Vec::new();
    for entry in index {
        if entry.0 == file {
            continue;
        }
        let root = dir(&entry.0);
        for item in &entry.1 {
            let ItemKind::Input(names) = &item.kind else {
                continue;
            };
            if names.iter().any(|n| {
                candidates(dir(&entry.0), root, n, false)
                    .iter()
                    .any(|c| c == file)
            }) {
                found.push((entry, item.range.start));
                break;
            }
        }
    }
    if found.is_empty() {
        return Ok(None);
    }
    let has_class =
        |e: &(String, Vec<Item>)| e.1.iter().any(|i| matches!(i.kind, ItemKind::DocClass));
    if found.iter().any(|(e, _)| has_class(e)) {
        found.retain(|(e, _)| has_class(e));
    }
    let near = |e: &(String, Vec<Item>)| common_prefix(dir(&e.0), dir(file));
    let best = found.iter().map(|(e, _)| near(e)).max().unwrap_or(0);
    found.retain(|(e, _)| near(e) == best);
    match found.as_slice() {
        [one] => Ok(Some(*one)),
        _ => Err(()),
    }
}

fn common_prefix(a: &str, b: &str) -> usize {
    a.split('/')
        .zip(b.split('/'))
        .take_while(|(x, y)| x == y)
        .count()
}

/// Paths to try for an include, in search order.
fn candidates(from_dir: &str, root: &str, name: &str, package: bool) -> Vec<String> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('/') || name.contains('\\') || name.contains(':') {
        return Vec::new();
    }
    let mut names = Vec::new();
    if package {
        names.push(if name.ends_with(".sty") {
            name.to_owned()
        } else {
            format!("{name}.sty")
        });
    } else if name.ends_with(".tex") {
        names.push(name.to_owned());
    } else {
        names.push(format!("{name}.tex"));
        names.push(name.to_owned());
    }
    let mut out = Vec::new();
    for name in names {
        for base in [from_dir, root, ""] {
            let joined = if base.is_empty() {
                name.clone()
            } else {
                format!("{base}/{name}")
            };
            if let Some(path) = normalize(&joined) {
                if !out.contains(&path) {
                    out.push(path);
                }
            }
        }
    }
    out
}

fn dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Collapse `.` and `..`; `None` if the path leaves the workspace or is empty.
fn normalize(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

enum ItemKind {
    /// A definition statement.
    Def,
    Input(Vec<String>),
    Package(Vec<String>),
    DocClass,
}

struct Item {
    kind: ItemKind,
    range: SourceRange,
}

/// Byte ranges of statically recognized document class and file-loading commands.
///
/// A host may replace these ranges with whitespace in a math preview after
/// resolving the preamble. The editor retains the original text and offsets.
/// Definitions, comments, verbatim text, and unrecognized directives are
/// left to the normal document parser.
pub fn preamble_directives(source: &str) -> Vec<SourceRange> {
    scan(source)
        .into_iter()
        .filter(|item| !matches!(item.kind, ItemKind::Def))
        .map(|item| item.range)
        .collect()
}

/// Top-level definitions and file-reading commands of a source, in order.
fn scan(source: &str) -> Vec<Item> {
    let tokens = lex(source);
    let cursor = Cursor {
        source,
        tokens: &tokens,
    };
    let mut items = Vec::new();
    let mut depth = 0usize;
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i].kind {
            TokenKind::OpenBrace => depth += 1,
            TokenKind::CloseBrace => depth = depth.saturating_sub(1),
            TokenKind::ControlWord if depth == 0 => {
                let start = tokens[i].span.start;
                let command = cursor.text(i);
                let parsed = match command {
                    "\\newcommand" | "\\renewcommand" | "\\providecommand" => cursor
                        .definition(i, Shape::Command)
                        .map(|end| (ItemKind::Def, end)),
                    "\\DeclareMathOperator" => cursor
                        .definition(i, Shape::Operator)
                        .map(|end| (ItemKind::Def, end)),
                    "\\DeclarePairedDelimiter" => cursor
                        .definition(i, Shape::Paired)
                        .map(|end| (ItemKind::Def, end)),
                    "\\def" | "\\gdef" => cursor
                        .definition(i, Shape::Def)
                        .map(|end| (ItemKind::Def, end)),
                    "\\input" | "\\include" => cursor
                        .file_names(i, false)
                        .map(|(names, end)| (ItemKind::Input(names), end)),
                    "\\usepackage" | "\\RequirePackage" => cursor
                        .file_names(i, true)
                        .map(|(names, end)| (ItemKind::Package(names), end)),
                    "\\documentclass" => cursor
                        .file_names(i, true)
                        .map(|(_, end)| (ItemKind::DocClass, end)),
                    _ => None,
                };
                if let Some((kind, end)) = parsed {
                    items.push(Item {
                        kind,
                        range: SourceRange::new(start, tokens[end - 1].span.end),
                    });
                    i = end;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    items
}

#[derive(Clone, Copy)]
enum Shape {
    Command,
    Operator,
    Paired,
    Def,
}

struct Cursor<'a> {
    source: &'a str,
    tokens: &'a [Token],
}

impl Cursor<'_> {
    fn text(&self, i: usize) -> &str {
        self.tokens[i].span.slice(self.source).unwrap_or("")
    }

    fn kind(&self, i: usize) -> Option<TokenKind> {
        self.tokens.get(i).map(|t| t.kind)
    }

    fn skip(&self, mut i: usize) -> usize {
        while self.kind(i).is_some_and(TokenKind::is_trivia) {
            i += 1;
        }
        i
    }

    /// Index after the group opening at `open`, if it closes.
    fn after_group(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        for i in open..self.tokens.len() {
            match self.tokens[i].kind {
                TokenKind::OpenBrace => depth += 1,
                TokenKind::CloseBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i + 1);
                    }
                }
                TokenKind::OpaqueTail => return None,
                _ => {}
            }
        }
        None
    }

    /// Index after a `{name}` or `\name`.
    fn after_name(&self, i: usize) -> Option<usize> {
        let i = self.skip(i);
        match self.kind(i)? {
            TokenKind::ControlWord | TokenKind::ControlSymbol => Some(i + 1),
            TokenKind::OpenBrace => self.after_group(i),
            _ => None,
        }
    }

    /// Index after an optional `[...]` starting at the next token, or `i`.
    fn after_optional(&self, i: usize) -> usize {
        let at = self.skip(i);
        if self.kind(at) != Some(TokenKind::OpenBracket) {
            return i;
        }
        let mut next = at + 1;
        while let Some(kind) = self.kind(next) {
            match kind {
                TokenKind::CloseBracket => return next + 1,
                TokenKind::OpenBrace => match self.after_group(next) {
                    Some(end) => next = end,
                    None => break,
                },
                TokenKind::CloseBrace | TokenKind::OpaqueTail => break,
                _ => next += 1,
            }
        }
        i
    }

    /// The token index one past the statement that starts at `i`.
    fn definition(&self, i: usize, shape: Shape) -> Option<usize> {
        let mut at = self.skip(i + 1);
        if self.kind(at) == Some(TokenKind::Star) {
            at += 1;
        }
        at = self.after_name(at)?;
        match shape {
            Shape::Command => {
                at = self.after_optional(at);
                at = self.after_optional(at);
                let body = self.skip(at);
                (self.kind(body) == Some(TokenKind::OpenBrace))
                    .then(|| self.after_group(body))
                    .flatten()
            }
            Shape::Operator | Shape::Paired => {
                let groups = if matches!(shape, Shape::Paired) { 2 } else { 1 };
                for _ in 0..groups {
                    let open = self.skip(at);
                    if self.kind(open) != Some(TokenKind::OpenBrace) {
                        return None;
                    }
                    at = self.after_group(open)?;
                }
                Some(at)
            }
            Shape::Def => {
                // Parameter text up to the body.
                while self.kind(at).is_some_and(|k| {
                    matches!(k, TokenKind::Parameter | TokenKind::Text) || k.is_trivia()
                }) {
                    at += 1;
                }
                (self.kind(at) == Some(TokenKind::OpenBrace))
                    .then(|| self.after_group(at))
                    .flatten()
            }
        }
    }

    /// File names of `\input{a}`, `\input a`, `\usepackage[o]{a,b}` and the index after.
    fn file_names(&self, i: usize, list: bool) -> Option<(Vec<String>, usize)> {
        let mut at = if list {
            self.after_optional(i + 1)
        } else {
            i + 1
        };
        at = self.skip(at);
        match self.kind(at)? {
            TokenKind::OpenBrace => {
                let end = self.after_group(at)?;
                let inner =
                    SourceRange::new(self.tokens[at].span.end, self.tokens[end - 1].span.start);
                let inner = inner.slice(self.source)?;
                if inner.contains(['{', '}', '\\', '%']) {
                    return None;
                }
                let names: Vec<String> = if list {
                    inner.split(',').map(|n| n.trim().to_owned()).collect()
                } else {
                    vec![inner.trim().to_owned()]
                };
                Some((names, end))
            }
            TokenKind::Text if !list => {
                let mut end = at;
                let mut name = String::new();
                while self.kind(end) == Some(TokenKind::Text) {
                    name.push_str(self.text(end));
                    end += 1;
                }
                Some((vec![name], end))
            }
            _ => None,
        }
    }
}

/// A small tokenizer for preambles. The document lexer treats `\input`,
/// `\usepackage` and friends as opaque, so this one reads them as plain commands.
fn lex(source: &str) -> Vec<Token> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &source[at..];
        let c = rest.chars().next().unwrap_or(' ');
        let (kind, len) = match c {
            '\\' => {
                let letters = rest[1..]
                    .bytes()
                    .take_while(u8::is_ascii_alphabetic)
                    .count();
                if letters > 0 {
                    let (kind, len) = crate::lexer::control(rest);
                    if matches!(kind, TokenKind::Verbatim | TokenKind::UnclosedVerbatim | TokenKind::RawEnvironment)
                        || (kind == TokenKind::OpaqueTail && &rest[1..1 + letters] == "begin")
                    {
                        (kind, len)
                    } else {
                        (TokenKind::ControlWord, 1 + letters)
                    }
                } else {
                    let next = rest[1..].chars().next().map_or(0, char::len_utf8);
                    (TokenKind::ControlSymbol, 1 + next)
                }
            }
            '%' => (TokenKind::Comment, rest.find('\n').unwrap_or(rest.len())),
            '\n' => (TokenKind::Newline, 1),
            ' ' | '\t' | '\r' => (
                TokenKind::Space,
                rest.bytes()
                    .take_while(|b| matches!(b, b' ' | b'\t' | b'\r'))
                    .count(),
            ),
            '{' => (TokenKind::OpenBrace, 1),
            '}' => (TokenKind::CloseBrace, 1),
            '[' => (TokenKind::OpenBracket, 1),
            ']' => (TokenKind::CloseBracket, 1),
            '*' => (TokenKind::Star, 1),
            '#' => (
                TokenKind::Parameter,
                1 + usize::from(rest.as_bytes().get(1).is_some_and(u8::is_ascii_digit)),
            ),
            c => (TokenKind::Text, c.len_utf8()),
        };
        tokens.push(Token {
            kind,
            span: SourceRange::new(at, at + len),
        });
        at += len;
    }
    tokens
}
