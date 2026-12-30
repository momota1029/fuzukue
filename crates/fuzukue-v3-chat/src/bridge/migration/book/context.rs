//! A standalone section may depend on the enclosing paper. Only accept a
//! document whose literal include graph actually visits this path. For
//! multiple editions, intersect declarations without choosing a parent.
use super::super::normalize::Common;
use super::{command, ensure, group, opaque, paths, Book, Leaf, Project, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Header {
    pub(super) class: bool,
    pub(super) body: Option<usize>,
}

pub(super) fn header(source: &str) -> Header {
    let mut result = Header::default();
    let mut text = source;
    while !text.is_empty() {
        if let Some(rest) = opaque(text) {
            text = rest;
        } else if let Some((name, rest)) = command(text) {
            if name == "documentclass" {
                result.class = true;
            } else if name == "begin" {
                if let Some(("document", tail)) = group(rest) {
                    result.body = Some(source.len() - tail.len());
                    break;
                }
            }
            text = rest;
        } else if text.starts_with('{') {
            let Some((_, rest)) = group(text) else { break };
            text = rest;
        } else {
            text = &text[text.chars().next().unwrap().len_utf8()..];
        }
    }
    result
}

// Some slide decks include a file several times, flipping literal
// \newif switches to select a different section of the file each time.
// Retain only declarations and assignments that affect this fragment.
// Never pick an arbitrary occurrence or duplicate an identical one.
type Switches<'a> = BTreeMap<&'a str, bool>;

fn each_appearance<'a>(
    tex: &'a str,
    parts: &[Range<usize>],
    mut visit: impl FnMut(&str, &'a str, &Switches<'a>) -> Option<()>,
) -> Option<()> {
    let mut values = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut at = 0;
    for part in parts {
        let mut declarations = String::new();
        let mut s = tex.get(at..part.start)?;
        let body = tex.get(part.clone())?;
        at = part.end;
        while let Some(i) = s.find(['%', '\\', '{']) {
            s = &s[i..];
            if let Some(rest) = opaque(s) {
                s = rest;
                continue;
            }
            if s.starts_with('{') {
                s = group(s)?.1;
                continue;
            }
            let (cmd, t) = command(s)?;
            s = t;
            if cmd == "newif" {
                let (name, t) = command(s.trim_start())?;
                if let Some(key) = name
                    .strip_prefix("if")
                    .filter(|k| !k.is_empty() && k.len() <= 64)
                {
                    if values.len() >= 128 {
                        return None;
                    }
                    if body.contains(&format!(r"\{name}")) {
                        values.insert(key, false);
                        declarations.push_str(&format!("\\newif\\{name}\n"));
                    }
                }
                s = t;
            } else if let Some(flag) = cmd
                .strip_suffix("true")
                .or_else(|| cmd.strip_suffix("false"))
                .and_then(|k| values.get_mut(k))
            {
                *flag = cmd.ends_with("true");
            }
        }
        if values.is_empty() || !seen.insert(values.clone()) {
            return None;
        }
        visit(&declarations, body, &values)?;
    }
    Some(())
}

fn appearances(tex: &str, parts: &[Range<usize>]) -> Option<String> {
    let mut out = String::new();
    each_appearance(tex, parts, |declarations, body, values| {
        out.push_str(declarations);
        for (key, flag) in values {
            out.push_str(&format!("\\{key}{flag}\n"));
        }
        out.push_str(body);
        out.push('\n');
        if out.len() > 4 * 1024 * 1024 {
            return None;
        }
        Some(())
    })?;
    Some(out)
}

// Limit this to top-level literal switches. Leave unfamiliar conditions,
// mutations within the body and unbalanced groups to normal alignment.
fn visible_spans(source: &str, values: &Switches<'_>) -> Option<Vec<Range<usize>>> {
    let len = source.len();
    let mut text = source;
    let mut spans = vec![];
    let mut start = 0;
    let mut active = true;
    let mut stack = vec![];
    let mut switched = false;
    while let Some(i) = text.find(['%', '\\', '{', '}', '$']) {
        text = &text[i..];
        if let Some(tail) = opaque(text).or_else(|| super::super::syntax::math(text).map(|m| m.3)) {
            text = tail;
            continue;
        }
        if text.starts_with('{') {
            text = group(text)?.1;
            continue;
        }
        let pos = len - text.len();
        let (cmd, tail) = command(text)?;
        text = tail;
        let was_active = active;
        if let Some(key) = cmd.strip_prefix("if") {
            if stack.len() >= 32 {
                return None;
            }
            stack.push((active, false));
            active &= *values.get(key)?;
            switched = true;
        } else if cmd == "else" {
            let (outer, seen) = stack.last_mut()?;
            if *seen {
                return None;
            }
            *seen = true;
            active = *outer && !active;
        } else if cmd == "fi" {
            active = stack.pop()?.0;
        } else if cmd == "newif"
            || cmd
                .strip_suffix("true")
                .or_else(|| cmd.strip_suffix("false"))
                .is_some_and(|key| values.contains_key(key))
        {
            return None;
        } else {
            continue;
        }
        if was_active && !source[start..pos].trim().is_empty() {
            spans.push(start..pos);
        }
        if spans.len() > 4096 {
            return None;
        }
        start = len - text.len();
    }
    if !stack.is_empty() || !switched {
        return None;
    }
    if !source[start..].trim().is_empty() {
        spans.push(start..len);
    }
    Some(spans)
}

impl Book {
    // A repeated Beamer include need not be a repetition on paper. Keep
    // literal addresses in *display* order for both navigation and edits.
    // Only split whole unmodified inputs, never assembled subtrees.
    pub(super) fn split_switched_leaves(&mut self) {
        let mut replacements = BTreeMap::new();
        // Each pass scans the prefix before the last occurrence. Bound
        // both the repeated scanning and the size of the resulting map.
        let mut budget = 32 << 20;
        let mut span_budget = 8192usize;
        for (path, parts) in &self.parts {
            if parts.len() < 2 || !path.to_ascii_lowercase().ends_with(".tex") {
                continue;
            }
            let cost = parts.last().unwrap().end;
            if cost > budget {
                break;
            }
            budget -= cost;
            let mut leaves = self
                .leaves
                .iter()
                .enumerate()
                .filter(|(_, l)| l.path == *path);
            let mut selections = vec![];
            let ok = each_appearance(&self.tex, parts, |_, body, values| {
                let (index, leaf) = leaves.next()?;
                if leaf.start != 0
                    || leaf.end != body.len()
                    || self.files.get(path)? != &super::stamp(body)
                {
                    return None;
                }
                let spans = visible_spans(body, values)?;
                span_budget = span_budget.checked_sub(spans.len())?;
                selections.push((index, spans));
                Some(())
            });
            if ok.is_some() && leaves.next().is_none() {
                replacements.extend(selections);
            }
        }
        if replacements.is_empty() {
            return;
        }
        for (index, leaf) in std::mem::take(&mut self.leaves).into_iter().enumerate() {
            if let Some(spans) = replacements.remove(&index) {
                self.leaves.extend(spans.into_iter().map(|r| Leaf {
                    path: leaf.path.clone(),
                    start: r.start,
                    end: r.end,
                }));
            } else {
                self.leaves.push(leaf);
            }
        }
    }

    // A chapter uses declarations from its enclosing manuscript, but the
    // only writable sources are its own body and unambiguous nested inputs.
    // Compare ranges in the expanded text before replacing the preamble.
    // A shared input may affect a sibling that the author cannot see here.
    fn select_chapter_sources(&mut self, path: &str) {
        let parts = &self.parts;
        let chapter = parts.get(path).map(Vec::as_slice);
        self.leaves.retain(|leaf| {
            if leaf.path == path {
                return true;
            }
            if !leaf.path.to_ascii_lowercase().ends_with(".tex") {
                return false;
            }
            let nested = parts.get(&leaf.path).map(Vec::as_slice);
            matches!((chapter, nested), (Some([outer]), Some([inner]))
                if outer.start <= inner.start && inner.end <= outer.end && !inner.is_empty())
        });
        // These indices refer to the complete document's leaves.
        self.inclusions.clear();
    }

    pub(super) fn part(
        project: &Project,
        path: &str,
        source: &str,
        allow_missing: bool,
        preview: Option<&std::collections::BTreeMap<String, String>>,
    ) -> Result<Option<Self>> {
        let current = header(source);
        if current.class || current.body.is_some() {
            return Ok(None);
        }
        let hint = paths::root(path, source);
        let mut dir = path.rsplit_once('/').map_or("", |p| p.0);
        let mut scanned = 0;
        let mut bytes = 0;
        let mut expanded = 0;
        loop {
            let mut selected: Option<(Self, usize, usize, String)> = None;
            let mut common = None;
            let mut same_body = true;
            let entries = match &hint {
                paths::Root::Named(master) => vec![(master.clone(), false)],
                paths::Root::Invalid => return Ok(None),
                paths::Root::Discover => match project.entries(dir, false) {
                    Ok(entries) => entries,
                    Err(_) => return Ok(None),
                },
            };
            for (candidate, folder) in entries {
                if folder || candidate == path || !candidate.to_ascii_lowercase().ends_with(".tex")
                {
                    continue;
                }
                // Discovery is optional. On ambiguity or budget exhaustion,
                // fall back to the fragment rather than guess a parent.
                scanned += 1;
                if scanned > 256 || bytes > 16 * 1024 * 1024 {
                    return Ok(None);
                }
                let root = match preview.and_then(|b| b.get(&candidate)) {
                    Some(text) => text.clone(),
                    None => match project.tex(&candidate) {
                        Ok(text) => text,
                        Err(_) => continue,
                    },
                };
                bytes += root.len();
                if !root.contains(r"\documentclass")
                    || ![r"\input", r"\include", r"\subfile"]
                        .iter()
                        .any(|s| root.contains(s))
                {
                    continue;
                }
                let declaration = header(&root);
                if !declaration.class || declaration.body.is_none() {
                    continue;
                }
                expanded += 1;
                if expanded > 24 {
                    return Ok(None);
                }
                let Ok(mut book) = Self::read_buffers(
                    project,
                    &candidate,
                    allow_missing,
                    preview.cloned().unwrap_or_default(),
                ) else {
                    continue;
                };
                let Some(parts) = book.parts.get(path) else {
                    continue;
                };
                let Some(start) = header(&book.tex).body else {
                    continue;
                };
                if parts.iter().any(|part| part.start < start) {
                    // A file containing only preamble declarations is not
                    // a section. Do not manufacture a body or title for it.
                    continue;
                }
                ensure!(
                    book.files.get(path) == Some(&super::stamp(source)),
                    "{path} が更新されました"
                );
                // For live previews retain all chapters and source spans.
                // An ambiguous parent must never silently select one edition.
                if preview.is_some() {
                    if selected.is_some() {
                        return Ok(None);
                    }
                    book.parent = Some(candidate);
                    selected = Some((book, 0, 0, String::new()));
                    continue;
                }
                let merged;
                let body = if let [part] = parts.as_slice() {
                    &book.tex[part.clone()]
                } else if let Some(text) = appearances(&book.tex, parts) {
                    merged = text;
                    &merged
                } else {
                    return Ok(None);
                };
                // Include top-level declarations in an earlier chapter (a
                // common arrangement in shared slide decks). Ordinary body
                // content, references and layout are never copied.
                let declarations = &book.tex[..parts[0].start];
                if let Some((other, _, end, first_body)) = &mut selected {
                    common
                        .get_or_insert_with(|| Common::read(&other.tex[..*end]))
                        .intersect(declarations);
                    same_body &= first_body == body;
                    if let Some(name) = other.parent.take() {
                        other.shared_parents.push(name);
                    }
                    other.shared_parents.push(candidate);
                    other.waiting.extend(book.waiting);
                    for (file, version) in book.files {
                        if let Some(previous) = other.files.insert(file.clone(), version.clone()) {
                            ensure!(previous == version, "{file} が更新されました");
                        }
                    }
                    other.styles.loaded.extend(book.styles.loaded);
                    other.styles.warnings.extend(book.styles.warnings);
                    continue;
                }
                let body = body.to_owned();
                let end = declarations.len();
                book.parent = Some(candidate);
                selected = Some((book, start, end, body));
            }
            if let Some((mut book, start, end, body)) = selected {
                if preview.is_some() {
                    return Ok(Some(book));
                }
                // All consulted files stay in the revision manifest. The
                // editable body and its map only cover the selected subtree.
                let Some(common) = common else {
                    book.external.parent(&book.tex);
                    let prior = &book.tex[start..end];
                    let extra = if [
                        r"\newcommand",
                        r"\newtheorem",
                        r"\renewcommand",
                        r"\providecommand",
                        r"\Declare",
                        r"\def",
                        r"\gdef",
                        r"\newif",
                        r"\definecolor",
                    ]
                    .iter()
                    .any(|cmd| prior.contains(cmd))
                    {
                        Common::read(prior).source().0
                    } else {
                        String::new()
                    };
                    let head = &book.tex[..start];
                    let preamble = match head.strip_suffix(r"\begin{document}") {
                        Some(before) if !extra.is_empty() => {
                            format!("{before}\n{extra}\\begin{{document}}")
                        }
                        _ => format!("{head}{extra}"),
                    };
                    book.select_chapter_sources(path);
                    book.tex = format!("{preamble}\n{body}\n\\end{{document}}\n");
                    return Ok(Some(book));
                };
                let (prelude, alternatives) = common.source();
                if prelude.is_empty() {
                    return Ok(None);
                }
                let mut part = Self::read_entry(project, path, allow_missing)?;
                part.shared_parents = book.shared_parents;
                part.shared_parents.sort();
                part.alternatives = alternatives;
                part.waiting.extend(book.waiting);
                for (file, version) in book.files {
                    if let Some(previous) = part.files.insert(file.clone(), version.clone()) {
                        ensure!(previous == version, "{file} が更新されました");
                    }
                }
                part.styles.loaded.extend(book.styles.loaded);
                part.styles.warnings.extend(book.styles.warnings);
                if same_body {
                    part.tex = body;
                }
                part.tex = format!(
                    "{prelude}\n\\begin{{document}}\n{}\n\\end{{document}}\n",
                    part.tex
                );
                return Ok(Some(part));
            }
            // An explicit but stale root must not select a different edition.
            if hint != paths::Root::Discover {
                return Ok(None);
            }
            if dir.is_empty() {
                let empty = std::collections::BTreeMap::new();
                let buffers = preview.unwrap_or(&empty);
                return Ok(
                    super::series::recognize(project, path, source, buffers).or_else(|| {
                        super::series::companion(project, path, source, allow_missing, buffers)
                    }),
                );
            }
            dir = dir.rsplit_once('/').map_or("", |p| p.0);
        }
    }

    pub(super) fn note_unavailable_root(&mut self, project: &Project, path: &str, source: &str) {
        let hint = paths::root(path, source);
        if hint == paths::Root::Discover {
            return;
        }
        let current = header(source);
        if current.class || current.body.is_some() {
            return;
        }
        if let paths::Root::Named(file) = hint {
            self.waiting.absent(project, &file);
        }
        self.styles.warnings.insert(
            "% !TeX root で指定した親原稿からこのファイルの読み込みを確認できないため、単独で変換"
                .into(),
        );
    }
}
