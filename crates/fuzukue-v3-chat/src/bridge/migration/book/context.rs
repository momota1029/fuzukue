//! A standalone section may depend on the enclosing paper. Only accept a
//! document whose literal include graph actually visits this path. For
//! multiple editions, intersect declarations without choosing a parent.
use super::super::normalize::Common;
use super::{command, ensure, group, opaque, Book, Project, Result};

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
fn appearances(tex: &str, parts: &[std::ops::Range<usize>]) -> Option<String> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut values = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut at = 0;
    let mut out = String::new();
    for part in parts {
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
                        out.push_str(&format!("\\newif\\{name}\n"));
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
        for (key, flag) in &values {
            out.push_str(&format!("\\{key}{flag}\n"));
        }
        out.push_str(body);
        out.push('\n');
        if out.len() > 4 * 1024 * 1024 {
            return None;
        }
    }
    Some(out)
}

impl Book {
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
        let mut dir = path.rsplit_once('/').map_or("", |p| p.0);
        let mut scanned = 0;
        let mut bytes = 0;
        let mut expanded = 0;
        loop {
            let mut selected: Option<(Self, usize, usize, String)> = None;
            let mut common = None;
            let mut same_body = true;
            let Ok(entries) = project.entries(dir, false) else {
                return Ok(None);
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
}
