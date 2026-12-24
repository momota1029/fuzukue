//! Some editions are split into consecutively numbered files without
//! retaining the \input driver. A filename alone is not evidence of a
//! common preamble. Require a unique complete, ordered label inventory
//! across several parts and keep the current bodies in the current order.
use super::{command, context::header, group, opaque, stamp, Book, Leaf, Project};
use std::collections::{BTreeMap, BTreeSet};

// All inventory checks, including checks for ambiguity, must see the
// same current edits as the text that is about to be displayed.
fn current(project: &Project, buffers: &BTreeMap<String, String>, path: &str) -> Option<String> {
    match buffers.get(path) {
        Some(s) => Some(s.clone()),
        None => project.tex(path).ok(),
    }
}

fn fragment(mut book: Book, path: &str, source: &str) -> Book {
    // The companion can supply declarations and references. Its body
    // and those of siblings are never targets for a jump or an edit.
    book.leaves = vec![Leaf {
        path: path.to_owned(),
        start: 0,
        end: source.len(),
    }];
    book
}

fn inventory(mut s: &str) -> Option<Vec<&str>> {
    let mut labels = vec![];
    while let Some(at) = s.find(['\\', '%']) {
        s = &s[at..];
        if let Some(t) = opaque(s) {
            s = t;
            continue;
        }
        let (key, t) = command(s)?;
        s = t;
        if matches!(key, "input" | "include" | "subfile") {
            return None;
        }
        if key == "label" {
            let (name, t) = group(s)?;
            if name.is_empty()
                || name.len() > 180
                || name.contains(['{', '}', '\\'])
                || labels.len() >= 40000
            {
                return None;
            }
            labels.push(name);
            s = t;
        }
    }
    Some(labels)
}

pub(super) fn recognize(
    project: &Project,
    path: &str,
    original: &str,
    buffers: &BTreeMap<String, String>,
) -> Option<Book> {
    let (dir, leaf) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = leaf.strip_suffix(".tex")?;
    let base = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    if base.is_empty()
        || base == stem
        || !base
            .to_ascii_lowercase()
            .trim_end_matches(['-', '_', '.'])
            .ends_with("part")
    {
        return None;
    }
    let mut parts = BTreeMap::new();
    for (name, folder) in project.entries(dir, false).ok()? {
        if folder {
            continue;
        }
        if let Some(n) = fuzukue_v3::leaf(&name)
            .strip_suffix(".tex")
            .and_then(|v| v.strip_prefix(base))
            .and_then(|v| v.parse::<usize>().ok())
        {
            if parts.insert(n, name).is_some() {
                return None;
            }
        }
    }
    if !(2..=128).contains(&parts.len()) || !parts.keys().copied().eq(1..=parts.len()) {
        return None;
    }
    let mut book = Book {
        buffers: buffers.clone(),
        ..Book::default()
    };
    let mut text = String::new();
    let mut sections = 0;
    for name in parts.values() {
        let part = book.file(project, name, false).ok()?;
        let h = header(&part);
        if h.class || h.body.is_some() {
            return None;
        }
        if !inventory(&part)?.is_empty() {
            sections += 1;
        }
        text.push_str(&part);
        text.push('\n');
    }
    if sections < 2 || book.files.get(path)? != &stamp(original) {
        return None;
    }
    let labels = inventory(&text)?;
    if labels.len() < 6 || labels.iter().collect::<BTreeSet<_>>().len() != labels.len() {
        return None;
    }
    // Never traverse unrelated projects. Stop at the same bounded search
    // limits as ordinary parent discovery, even after finding a first match.
    let mut folders = vec![(dir.to_owned(), 0usize)];
    let mut visited = 0;
    let mut bytes = 0;
    let mut result = None;
    while let Some((folder, depth)) = folders.pop() {
        for (name, subdir) in project.entries(&folder, false).ok()? {
            if subdir {
                if depth < 4 {
                    visited += 1;
                    folders.push((name, depth + 1));
                }
            } else if name.ends_with(".tex") && !book.files.contains_key(&name) {
                visited += 1;
                let s = current(project, buffers, &name)?;
                bytes += s.len();
                if bytes > 16 * 1024 * 1024 {
                    return None;
                }
                let h = header(&s);
                if let Some(end) = h.body.filter(|_| h.class) {
                    if inventory(&s[end..]).is_some_and(|v| v == labels) {
                        if result.is_some() || book.bytes + s.len() > 4 * 1024 * 1024 {
                            return None;
                        }
                        result = Some((name, stamp(&s), s[..end].to_string()));
                    }
                }
            }
            if visited > 256 {
                return None;
            }
        }
    }
    let (source, revision, preamble) = result?;
    book.files.insert(source.clone(), revision);
    book.definitions = Some(source);
    book.external
        .parent(&format!("{preamble}\n{text}\n\\end{{document}}"));
    book.tex = format!("{preamble}\n{original}\n\\end{{document}}\n");
    Some(fragment(book, path, original))
}

// Card renderers sometimes keep the transitions in a directory beside the
// generated paper. They are not \input files. Only use such a companion for
// declarations and target numbers when an entire group of fragments agrees.
pub(super) fn companion(
    project: &Project,
    path: &str,
    source: &str,
    allow_missing: bool,
    buffers: &BTreeMap<String, String>,
) -> Option<Book> {
    let (dir, _) = path.rsplit_once('/')?;
    let parent = dir.rsplit_once('/').map_or("", |p| p.0);
    let mut wanted = BTreeSet::new();
    let mut siblings = BTreeMap::new();
    let mut bytes = 0usize;
    for (file, folder) in project.entries(dir, false).ok()? {
        if folder || !file.ends_with(".tex") {
            continue;
        }
        if siblings.len() >= 32 {
            return None;
        }
        let text = current(project, buffers, &file)?;
        bytes += text.len();
        if bytes > 2 * 1024 * 1024 {
            return None;
        }
        let h = header(&text);
        if h.class || h.body.is_some() || !inventory(&text)?.is_empty() {
            return None;
        }
        let mut rest = text.as_str();
        let mut referenced = false;
        while let Some(at) = rest.find(['\\', '%']) {
            rest = &rest[at..];
            if let Some(t) = opaque(rest) {
                rest = t;
                continue;
            }
            let (cmd, t) = command(rest)?;
            rest = t;
            if matches!(cmd, "ref" | "eqref" | "cref" | "Cref" | "autoref") {
                let (names, t) = group(t.strip_prefix('*').unwrap_or(t))?;
                rest = t;
                for key in names.split(',').map(str::trim) {
                    if key.is_empty() || key.len() > 180 || wanted.len() >= 4096 {
                        return None;
                    }
                    wanted.insert(key.to_string());
                    referenced = true;
                }
            }
        }
        if !referenced {
            return None;
        }
        siblings.insert(file, stamp(&text));
    }
    if siblings.len() < 2 || siblings.get(path)? != &stamp(source) || wanted.len() < 6 {
        return None;
    }
    let mut result = None;
    let mut scanned = 0;
    for (candidate, folder) in project.entries(parent, false).ok()? {
        if folder || !candidate.ends_with(".tex") {
            continue;
        }
        scanned += 1;
        if scanned > 32 {
            return None;
        }
        let root = current(project, buffers, &candidate)?;
        bytes += root.len();
        if bytes > 8 * 1024 * 1024 {
            return None;
        }
        if !header(&root).class
            || root
                .lines()
                .filter(|s| s.trim_start().starts_with("% card "))
                .take(2)
                .count()
                < 2
        {
            continue;
        }
        let mut book =
            Book::read_buffers(project, &candidate, allow_missing, buffers.clone()).ok()?;
        let end = header(&book.tex).body?;
        if siblings.keys().any(|key| book.files.contains_key(key)) {
            return None;
        }
        book.external.parent(&book.tex);
        let found = book
            .external
            .entries()
            .map(|(k, _)| k)
            .collect::<BTreeSet<_>>();
        if !wanted.iter().all(|k| found.contains(k.as_str())) {
            continue;
        }
        if result.is_some()
            || book.files.len() + siblings.len() > 512
            || book.bytes + source.len() > 4 * 1024 * 1024
        {
            return None;
        }
        book.files.extend(siblings.clone());
        book.companion = Some(candidate);
        book.tex.truncate(end);
        book.tex.push('\n');
        book.tex.push_str(source);
        book.tex.push_str("\n\\end{document}\n");
        result = Some(fragment(book, path, source));
    }
    result
}
