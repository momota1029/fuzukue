//! Citation queries are scoped to the saved manuscript and its literal inputs.
//! Only search looks beyond the bibliographies declared by this root.
use super::{document_path, read_error, read_snapshot_with_limit};
use crate::{bibtex, ActorId, Error, ToryoCore, WorkspaceId};
use fuzukue_server_protocol::{
    CitationDiagnostics, CitationLocation, CitationLocations, CitationMatch, CitationUsage,
    DocumentRange, DocumentSnapshot, UndefinedCitation, UnusedCitation,
};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fs,
    io::Read,
    ops::Range,
    path::{Path, PathBuf},
    sync::LazyLock,
};

mod literature;

impl ToryoCore {
    fn citation_root(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        relative_path: &str,
    ) -> Result<Manuscript, Error> {
        if workspace.0 == fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT {
            return Manuscript::load(&self.resolve_document_path(
                actor,
                workspace,
                relative_path,
            )?);
        }
        let project = self.document_root(actor, workspace)?;
        Manuscript::load_project(&project, relative_path)
    }

    pub fn search_citations(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        relative_path: &str,
        query: &str,
        limit: u32,
    ) -> Result<Vec<CitationMatch>, Error> {
        self.citation_root(actor, workspace, relative_path)?
            .search(query, limit)
    }

    pub fn citation_locations(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        relative_path: &str,
        key: &str,
        bib_file: Option<&str>,
        offset: usize,
    ) -> Result<CitationLocations, Error> {
        self.citation_root(actor, workspace, relative_path)?
            .locations(key, bib_file, offset)
    }

    pub fn check_citations(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        relative_path: &str,
    ) -> Result<CitationDiagnostics, Error> {
        self.citation_root(actor, workspace, relative_path)?
            .diagnostics()
    }
}

struct Manuscript {
    root: PathBuf,
    entry: String,
    sources: HashMap<String, DocumentSnapshot>,
    declared: BTreeMap<String, Bibliography>,
    budget: usize,
    sites: Vec<Site>,
    // TeX names a key only. Keep its occurrences once and bind them only
    // to declared definitions in this root, retaining any ambiguity.
    index: HashMap<String, References>,
    wildcards: Vec<usize>,
}

struct Site {
    key: String,
    file: String,
    range: DocumentRange,
    line: usize,
    column: usize,
    listed: bool,
}

#[derive(Default)]
struct References {
    definitions: Vec<String>,
    sites: Vec<usize>,
    count: usize,
}

impl Manuscript {
    fn load_project(project: &Path, relative: &str) -> Result<Self, Error> {
        let file = document_path(project, relative)?;
        let shared = project
            .join(".kyogo")
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir());
        Self::load_with_bibliography(&file, shared.then_some(project))
    }

    fn load(file: &Path) -> Result<Self, Error> {
        Self::load_with_bibliography(file, None)
    }

    fn load_with_bibliography(file: &Path, shared: Option<&Path>) -> Result<Self, Error> {
        let root = file.parent().ok_or(Error::InvalidInput)?.to_owned();
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(Error::InvalidInput)?;
        let mut paper = Self {
            root,
            entry: name.to_owned(),
            sources: HashMap::new(),
            declared: BTreeMap::new(),
            budget: BIB_BYTES,
            sites: Vec::new(),
            index: HashMap::new(),
            wildcards: Vec::new(),
        };
        let mut sources = VecDeque::from([name.to_owned()]);
        let mut declared = BTreeSet::new();
        let mut bytes = 0;
        while let Some(file) = sources.pop_front() {
            if paper.sources.contains_key(&file) {
                continue;
            }
            let snapshot = read_snapshot_with_limit(&document_path(&paper.root, &file)?)?;
            let source = &snapshot.text;
            bytes += source.len();
            if paper.sources.len() >= 512 || bytes > 2 * 1024 * 1024 {
                return Err(Error::DocumentTooLarge);
            }
            let mut position = key_positions(source);
            scan(source, |command, value, range| {
                match command {
                    "input" | "include" => {
                        if let Some(path) = resolve(&paper.root, &file, value, "tex")? {
                            sources.push_back(path);
                        }
                    }
                    "bibliography" | "addbibresource" => {
                        if let Some(path) = resolve(&paper.root, &file, value, "bib")? {
                            declared.insert((false, path));
                        } else if let Some(project) =
                            shared.filter(|p| *p != paper.root && !value.contains('/'))
                        {
                            // Nested kyogo manuscripts may declare a shared project bibliography.
                            // Try only a literal basename after the local search has failed.
                            if let Some(path) = resolve(project, "", value, "bib")? {
                                declared.insert((true, path));
                            }
                        }
                    }
                    _ => {
                        let (line, column) = position(range.start);
                        let listed = command == "nocite";
                        let id = paper.sites.len();
                        if listed && value == "*" {
                            paper.wildcards.push(id);
                        } else {
                            let refs = paper.index.entry(value.to_owned()).or_default();
                            refs.count += usize::from(!listed);
                            refs.sites.push(id);
                        }
                        paper.sites.push(Site {
                            key: value.to_owned(),
                            file: file.clone(),
                            range: offsets(range),
                            line,
                            column,
                            listed,
                        });
                    }
                }
                Ok(())
            })?;
            drop(position);
            paper.sources.insert(file, snapshot);
        }
        for (is_shared, file) in declared {
            let base = if is_shared {
                shared.ok_or(Error::InvalidRoot)?
            } else {
                &paper.root
            };
            let bib = bibliography(base, &file, &mut paper.budget)?;
            // This label is never fed back to the filesystem.
            let depth = paper
                .root
                .strip_prefix(base)
                .map_err(|_| Error::OutsideWorkspace)?
                .components()
                .count();
            let file = format!("{}{file}", "../".repeat(depth));
            for (key, _) in &bib.entries {
                paper
                    .index
                    .entry(key.clone())
                    .or_default()
                    .definitions
                    .push(file.clone());
            }
            paper.declared.insert(file, bib);
        }
        Ok(paper)
    }

    fn usage(&self, key: &str, file: &str) -> CitationUsage {
        let refs = self
            .index
            .get(key)
            .filter(|r| r.definitions.iter().any(|p| p == file));
        CitationUsage {
            count: refs.map_or(0, |r| r.count),
            listed: refs.is_some_and(|r| !self.wildcards.is_empty() || r.count < r.sites.len()),
            ambiguous: refs.is_some_and(|r| r.definitions.len() > 1),
            declared: refs.is_some(),
        }
    }

    fn locations(
        &self,
        key: &str,
        bib_file: Option<&str>,
        offset: usize,
    ) -> Result<CitationLocations, Error> {
        let refs = self.index.get(key).ok_or(Error::NotFound)?;
        // A picker path is a filter on the index, never a path to open.
        if bib_file.is_some_and(|file| !refs.definitions.iter().any(|p| p == file)) {
            return Err(Error::NotFound);
        }
        let mut sites: Vec<_> = refs.sites.iter().map(|&id| &self.sites[id]).collect();
        if !refs.definitions.is_empty() {
            sites.extend(self.wildcards.iter().map(|&id| &self.sites[id]));
        }
        sites.sort_by_key(|s| (s.listed, &s.file, s.range.start));
        // Bound previews and page large books to fit the bridge's 1 MiB frames.
        let end = sites.len().min(offset.saturating_add(128));
        let locations = sites
            .get(offset..end)
            .ok_or(Error::InvalidInput)?
            .iter()
            .map(|site| {
                let snapshot = &self.sources[&site.file];
                CitationLocation {
                    file: site.file.clone(),
                    revision: snapshot.revision.clone(),
                    range: site.range.clone(),
                    line: site.line,
                    column: site.column,
                    listed: site.listed,
                    preview: preview(&snapshot.text, site.range.start),
                }
            })
            .collect();
        Ok(CitationLocations {
            root: self.entry.clone(),
            definitions: refs.definitions.clone(),
            locations,
            next_offset: (end < sites.len()).then_some(end),
        })
    }

    fn diagnostics(self) -> Result<CitationDiagnostics, Error> {
        let mut unused = Vec::new();
        if self.wildcards.is_empty() {
            for (bib_file, bib) in self.declared {
                let mut position = key_positions(&bib.text);
                for (key, entry) in bib.entries {
                    if self.index[&key].sites.is_empty() {
                        unused.push(UnusedCitation {
                            key,
                            bib_file: bib_file.clone(),
                            line: Some(position(entry.key_span.start).0),
                            range: offsets(entry.key_span),
                        });
                    }
                }
            }
        }
        let undefined = self
            .sites
            .into_iter()
            .filter(|site| {
                !(site.listed && site.key == "*") && self.index[&site.key].definitions.is_empty()
            })
            .map(|site| UndefinedCitation {
                key: site.key,
                file: site.file,
                range: site.range,
                line: Some(site.line),
                column: Some(site.column),
            })
            .collect();
        Ok(CitationDiagnostics { undefined, unused })
    }

    fn search(&self, query: &str, limit: u32) -> Result<Vec<CitationMatch>, Error> {
        let query = query.trim().to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        let mut budget = self.budget;
        let mut results = Vec::new();
        // Rank and limit each tier before looking at other papers' files.
        for declared in [true, false] {
            if results.len() >= limit as usize {
                break;
            }
            let files = if declared {
                self.declared.keys().cloned().collect()
            } else {
                self.other_files()
            };
            let mut matches = Vec::new();
            for file in files {
                let other;
                let bib = if let Some(bib) = self.declared.get(&file) {
                    bib
                } else {
                    // An unrelated malformed file cannot break the picker.
                    let Ok(bib) = bibliography(&self.root, &file, &mut budget) else {
                        continue;
                    };
                    other = bib;
                    &other
                };
                for (key, entry) in &bib.entries {
                    let title = entry.fields.get("title").cloned();
                    let authors = entry
                        .fields
                        .get("author")
                        .map(|a| names(a))
                        .unwrap_or_default();
                    let year = entry.fields.get("year").cloned().or_else(|| {
                        entry
                            .fields
                            .get("date")?
                            .split('-')
                            .next()
                            .map(str::to_owned)
                    });
                    let lower = key.to_lowercase();
                    let metadata = format!(
                        "{} {} {}",
                        title.as_deref().unwrap_or_default(),
                        authors.join(" "),
                        year.as_deref().unwrap_or_default()
                    )
                    .to_lowercase();
                    if !words
                        .iter()
                        .all(|word| lower.contains(word) || metadata.contains(word))
                    {
                        continue;
                    }
                    let rank = if lower == query {
                        0
                    } else if lower.starts_with(&query) {
                        1
                    } else if lower.contains(&query) {
                        2
                    } else {
                        3
                    };
                    matches.push((
                        rank,
                        CitationMatch {
                            usage: Some(self.usage(key, &file)),
                            key: key.clone(),
                            title,
                            authors,
                            year,
                            bib_file: file.clone(),
                            span: offsets(entry.span.clone()),
                        },
                    ));
                }
            }
            matches
                .sort_by(|(a, x), (b, y)| (a, &x.key, &x.bib_file).cmp(&(b, &y.key, &y.bib_file)));
            results.extend(
                matches
                    .into_iter()
                    .take(limit as usize - results.len())
                    .map(|(_, entry)| entry),
            );
        }
        Ok(results)
    }

    fn other_files(&self) -> BTreeSet<String> {
        let mut files = BTreeSet::new();
        let mut dirs = VecDeque::from([String::new()]);
        let mut remaining = 8192usize;
        while let Some(dir) = dirs.pop_front() {
            let path = if dir.is_empty() {
                self.root.clone()
            } else {
                let Ok(path) = document_path(&self.root, &dir) else {
                    continue;
                };
                path
            };
            let Ok(entries) = fs::read_dir(path) else {
                continue;
            };
            for entry in entries.flatten() {
                if remaining == 0 {
                    return files;
                }
                remaining -= 1;
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if name.starts_with('.') || name.contains('\\') {
                    continue;
                }
                let relative = if dir.is_empty() {
                    name.clone()
                } else {
                    format!("{dir}/{name}")
                };
                if kind.is_dir() && !matches!(name.as_str(), "target" | "node_modules") {
                    dirs.push_back(relative);
                } else if kind.is_file()
                    && name.to_ascii_lowercase().ends_with(".bib")
                    && !self.declared.contains_key(&relative)
                {
                    files.insert(relative);
                }
            }
        }
        files
    }
}

// Keep the key visible even in paragraphs written as one long source line.
fn preview(text: &str, start: usize) -> String {
    let left = text[..start]
        .char_indices()
        .rev()
        .take(52)
        .take_while(|&(_, ch)| ch != '\n')
        .last()
        .map_or(start, |(pos, _)| pos);
    let right = text[start..]
        .char_indices()
        .take(88)
        .take_while(|&(_, ch)| ch != '\n')
        .last()
        .map_or(start, |(pos, ch)| start + pos + ch.len_utf8());
    format!(
        "{}{}{}",
        if left > 0 && !text[..left].ends_with('\n') {
            "…"
        } else {
            ""
        },
        text[left..right].trim(),
        if right < text.len() && !text[right..].starts_with('\n') {
            "…"
        } else {
            ""
        },
    )
}

// Walk each saved file once in key order, counting Unicode characters, not bytes.
fn key_positions(text: &str) -> impl FnMut(usize) -> (usize, usize) + '_ {
    let (mut previous, mut line, mut column) = (0, 1, 1);
    move |offset| {
        // A nested citation in an optional argument can precede its outer key.
        if offset < previous {
            (previous, line, column) = (0, 1, 1);
        }
        for ch in text[previous..offset].chars() {
            if ch == '\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        previous = offset;
        (line, column)
    }
}

fn offsets(range: Range<usize>) -> DocumentRange {
    DocumentRange {
        start: range.start,
        end: range.end,
    }
}

// Match SudaRe's resolution order: root first, then the including directory.
// Normalize internal ../ components, but never leave the manuscript directory.
fn resolve(root: &Path, file: &str, value: &str, ext: &str) -> Result<Option<String>, Error> {
    if value.contains(['\\', '{', '}', '#', '\0']) || value.starts_with('/') {
        return Ok(None);
    }
    let local = file.rsplit_once('/').map_or("", |(parent, _)| parent);
    for base in ["", local] {
        let mut parts: Vec<_> = base.split('/').filter(|s| !s.is_empty()).collect();
        let mut outside = false;
        for part in value.split('/') {
            match part {
                "" | "." => (),
                ".." => {
                    if parts.pop().is_none() {
                        outside = true;
                        break;
                    }
                }
                _ => parts.push(part),
            }
        }
        if outside || parts.is_empty() {
            continue;
        }
        let mut path = parts.join("/");
        if !path
            .rsplit_once('.')
            .is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case(ext))
        {
            path.push('.');
            path.push_str(ext);
        }
        match document_path(root, &path) {
            Ok(_) => return Ok(Some(path)),
            Err(Error::NotFound) => (),
            Err(error) => return Err(error),
        }
        if local.is_empty() {
            break;
        }
    }
    Ok(None)
}

// Libraries can be larger than the editable document limit. Bound total input per query.
const BIB_BYTES: usize = 16 * 1024 * 1024;

struct Bibliography {
    text: String,
    entries: Vec<(String, bibtex::Entry)>,
}

fn bibliography(root: &Path, file: &str, budget: &mut usize) -> Result<Bibliography, Error> {
    let path = document_path(root, file)?;
    let meta = fs::symlink_metadata(&path).map_err(read_error)?;
    if !meta.is_file() {
        return Err(Error::InvalidInput);
    }
    if meta.len() > *budget as u64 {
        return Err(Error::DocumentTooLarge);
    }
    let mut text = String::new();
    fs::File::open(path)
        .map_err(read_error)?
        .take(*budget as u64 + 1)
        .read_to_string(&mut text)
        .map_err(read_error)?;
    *budget = budget
        .checked_sub(text.len())
        .ok_or(Error::DocumentTooLarge)?;
    let mut entries = Vec::new();
    bibtex::visit(&text, |key, entry| {
        entries.push((key, entry));
        Ok(())
    })
    .map_err(|_| Error::InvalidInput)?;
    Ok(Bibliography { text, entries })
}

fn names(value: &str) -> Vec<String> {
    let mut authors = Vec::new();
    let mut depth = 0usize;
    let mut name = Vec::new();
    for word in value.split_whitespace() {
        if depth == 0 && word.eq_ignore_ascii_case("and") {
            if !name.is_empty() {
                authors.push(name.join(" "));
                name.clear();
            }
        } else {
            for ch in word.chars() {
                match ch {
                    '{' => depth += 1,
                    '}' => depth = depth.saturating_sub(1),
                    _ => (),
                }
            }
            name.push(word);
        }
    }
    if !name.is_empty() {
        authors.push(name.join(" "));
    }
    authors
}

// Blank comments without changing byte offsets, including comments between keys.
// A control symbol such as \% or \\ consumes its second character.
fn scan(
    source: &str,
    mut visit: impl FnMut(&str, &str, Range<usize>) -> Result<(), Error>,
) -> Result<(), Error> {
    static TOKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\(?:[a-zA-Z@]+|[^\n])|%[^\n]*").unwrap());
    let mut commands = Vec::new();
    let mut text = source.as_bytes().to_vec();
    let mut cursor = 0;
    while let Some(token) = TOKEN.find_at(source, cursor) {
        cursor = token.end();
        if token.as_str().starts_with('%') {
            text[token.range()].fill(b' ');
            continue;
        }
        let name = &token.as_str()[1..];
        let rest = &source[cursor..];
        match name {
            "verb" => {
                let body = rest.strip_prefix('*').unwrap_or(rest);
                if let Some(c) = body.chars().next() {
                    if let Some(end) = body[c.len_utf8()..].find(c) {
                        cursor = source.len() - body.len() + end + c.len_utf8() * 2;
                    }
                }
            }
            "begin" => {
                if let Some((env, tail)) = rest
                    .trim_start()
                    .strip_prefix('{')
                    .and_then(|r| r.split_once('}'))
                {
                    if matches!(
                        env,
                        "verbatim" | "verbatim*" | "Verbatim" | "lstlisting" | "minted" | "comment"
                    ) {
                        let close = format!(r"\end{{{env}}}");
                        cursor = tail.find(&close).map_or(source.len(), |i| {
                            source.len() - tail.len() + i + close.len()
                        });
                    }
                }
            }
            "input" | "include" | "bibliography" | "addbibresource" | "nocite" | "cite"
            | "citep" | "citet" | "parencite" | "textcite" | "autocite" | "footcite" => {
                commands.push((name, cursor))
            }
            "end" if rest.trim_start().starts_with("{document}") => break,
            _ => (),
        }
    }
    let text = String::from_utf8(text).expect("comments replaced by ASCII spaces");
    for (name, offset) in commands {
        let mut tail = text[offset..].trim_start();
        tail = tail.strip_prefix('*').unwrap_or(tail).trim_start();
        while tail.starts_with('[') {
            let mut depth = 0usize;
            let mut chars = tail.char_indices();
            while let Some((i, c)) = chars.next() {
                match c {
                    '\\' => {
                        chars.next();
                    }
                    '{' | '[' => depth += 1,
                    '}' if depth > 1 => depth -= 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            tail = tail[i + 1..].trim_start();
                            break;
                        }
                    }
                    _ => (),
                }
            }
            if depth != 0 {
                break;
            }
        }
        let mut start = text.len() - tail.len();
        let body = if let Some(tail) = tail.strip_prefix('{') {
            let Some((body, _)) = tail.split_once('}') else {
                continue;
            };
            if body.contains('{') {
                continue;
            }
            start += 1;
            body
        } else if name == "input" {
            tail.split_whitespace().next().unwrap_or_default()
        } else {
            continue;
        };
        for item in body.split(',') {
            let key = item.trim();
            if !key.is_empty() && !key.contains('\\') {
                let at = start + item.len() - item.trim_start().len();
                visit(name, key, at..at + key.len())?;
            }
            start += item.len() + 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paper() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        fs::create_dir(p.join("sub")).unwrap();
        fs::write(
            p.join("main.tex"),
            r"\input{sub/part}\cite{a, 不明 }
            \citep*[see][p. 1]{b}\citet{c}\textcite{d}\parencite{e}\autocite{f}
            \nocite{g} % \cite{ignored}
            \verb|\cite{ignore}| \\cite{not-a-command}
            \begin{verbatim}\cite{ignore}\end{verbatim}
            \end{document}\cite{skip}",
        )
        .unwrap();
        fs::write(
            p.join("sub/part.tex"),
            "\\include{more}\r\n\\bibliography{local, shared.bib}",
        )
        .unwrap();
        fs::write(p.join("sub/more.tex"), "日本語\\input{main}\n\\cite{a, % ignore\n 不明, missing}\n\\addbibresource[location=local]{extra.bib}").unwrap();
        fs::write(p.join("sub/local.bib"), r"@book{a, title={雲の中}, author={A Lee and {Arts and Science}}, year=2026} @misc{b} @misc{c}").unwrap();
        fs::write(p.join("shared.bib"), "@misc{d} @misc{e} @misc{f} @misc{g}").unwrap();
        fs::write(p.join("extra.bib"), "% 題\n@misc( unused, title={Sky})").unwrap();
        fs::write(
            p.join("other.tex"),
            r"\bibliography{other,extra}\cite{unused}",
        )
        .unwrap();
        fs::write(p.join("other.bib"), "@misc{missing} @misc{lee} @misc{不明}").unwrap();
        dir
    }

    #[test]
    fn citations_rank_declared_files_before_exact_external_keys_and_preserve_metadata() {
        let dir = paper();
        let root = Manuscript::load(&dir.path().join("main.tex")).unwrap();
        assert!(root.search("", 0).unwrap().is_empty());
        let all = root.search("", 100).unwrap();
        assert_eq!(all.len(), 11);
        let found = root.search("LEE", 2).unwrap();
        assert_eq!(found[0].key, "a");
        assert_eq!(found[1].key, "lee");
        assert_eq!(root.search("雲 2026 Lee", 1).unwrap(), found[..1]);
        let hit = &found[0];
        assert_eq!(hit.authors, ["A Lee", "{Arts and Science}"]);
        assert_eq!(hit.title.as_deref(), Some("雲の中"));
        assert_eq!(hit.year.as_deref(), Some("2026"));
        let data = fs::read_to_string(dir.path().join(&hit.bib_file)).unwrap();
        assert_eq!(
            &data[hit.span.start..hit.span.end],
            data.split(" @misc").next().unwrap()
        );
    }

    #[test]
    fn citations_check_only_reachable_sources_and_definitions_at_exact_offsets() {
        let dir = paper();
        let main = dir.path().join("main.tex");
        let result = Manuscript::load(&main).unwrap().diagnostics().unwrap();
        assert_eq!(
            result
                .undefined
                .iter()
                .map(|s| s.key.as_str())
                .collect::<Vec<_>>(),
            ["不明", "不明", "missing"]
        );
        assert_eq!(result.undefined[1].file, "sub/more.tex");
        assert_eq!(result.undefined[1].line, Some(3));
        assert_eq!(result.undefined[1].column, Some(2));
        assert_eq!(result.undefined[2].column, Some(6));
        for site in result.undefined {
            let data = fs::read_to_string(dir.path().join(site.file)).unwrap();
            assert_eq!(&data[site.range.start..site.range.end], site.key);
        }
        assert_eq!(result.unused.len(), 1);
        let entry = &result.unused[0];
        assert_eq!(entry.bib_file, "extra.bib");
        assert_eq!(entry.line, Some(2));
        let data = fs::read_to_string(dir.path().join(&entry.bib_file)).unwrap();
        assert_eq!(&data[entry.range.start..entry.range.end], "unused");
        let other = Manuscript::load(&dir.path().join("other.tex"))
            .unwrap()
            .diagnostics()
            .unwrap();
        assert!(other.undefined.is_empty());
        assert!(other.unused.iter().all(|u| u.bib_file == "other.bib"));
        fs::write(&main, r"\input{sub/part}\nocite{*}\nocite{undefined}").unwrap();
        let result = Manuscript::load(&main).unwrap().diagnostics().unwrap();
        assert!(result.unused.is_empty());
        assert_eq!(result.undefined[0].key, "undefined");
    }

    #[test]
    fn locations_use_each_saved_file_and_the_key_line_in_multiline_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let main = root.join("main.tex");
        fs::write(&main, r"\input{part}\bibliography{reading}").unwrap();
        fs::write(root.join("part.tex"), "a\r\n日本語\\cite{x, y}").unwrap();
        fs::write(
            root.join("reading.bib"),
            "% 題\r\n@book{\r\n  z}\r\n\r\n@misc{a}",
        )
        .unwrap();
        let result = Manuscript::load(&main).unwrap().diagnostics().unwrap();
        let sites: Vec<_> = result
            .undefined
            .iter()
            .map(|s| (s.file.as_str(), s.line, s.column))
            .collect();
        assert_eq!(
            sites,
            [
                ("part.tex", Some(2), Some(10)),
                ("part.tex", Some(2), Some(13))
            ]
        );
        let entries: Vec<_> = result
            .unused
            .iter()
            .map(|s| (s.key.as_str(), s.line))
            .collect();
        assert_eq!(entries, [("z", Some(3)), ("a", Some(5))]);
    }

    #[test]
    fn reverse_index_follows_input_chains_and_tracks_each_key_and_listing() {
        let dir = paper();
        let p = dir.path();
        let main = p.join("main.tex");
        let mut source = fs::read_to_string(&main).unwrap();
        source = source.replace(
            r"\end{document}",
            r"\footcite*[see][{p. 4}]{a,b}
\nocite{*}\end{document}",
        );
        fs::write(&main, source).unwrap();
        let root = Manuscript::load(&main).unwrap();
        let result = root.locations("a", Some("sub/local.bib"), 0).unwrap();
        assert_eq!(result.root, "main.tex");
        assert_eq!(result.definitions, ["sub/local.bib"]);
        assert_eq!(result.locations.len(), 4);
        assert_eq!(result.locations[2].file, "sub/more.tex");
        assert_eq!(
            (result.locations[2].line, result.locations[2].column),
            (2, 7)
        );
        assert!(result.locations[1].preview.contains("footcite*"));
        for (i, site) in result.locations.iter().enumerate() {
            let text = fs::read_to_string(p.join(&site.file)).unwrap();
            assert_eq!(site.listed, i == 3);
            assert_eq!(
                &text[site.range.start..site.range.end],
                if site.listed { "*" } else { "a" }
            );
            assert_eq!(site.revision, DocumentSnapshot::new(text).revision);
        }
        for (key, count) in [
            ("a", 3),
            ("b", 2),
            ("c", 1),
            ("d", 1),
            ("e", 1),
            ("f", 1),
            ("g", 0),
            ("unused", 0),
        ] {
            let hit = root.search(key, 1).unwrap().remove(0);
            assert_eq!(hit.key, key);
            assert_eq!(
                hit.usage,
                Some(CitationUsage {
                    count,
                    listed: true,
                    ambiguous: false,
                    declared: true
                })
            );
        }
        let explicit = root.locations("g", None, 0).unwrap();
        assert_eq!(explicit.locations.len(), 2);
        assert!(explicit.locations.iter().all(|s| s.listed));
        let missing = root.locations("不明", None, 0).unwrap();
        assert!(missing.definitions.is_empty());
        assert_eq!(missing.locations.len(), 2);
        assert_eq!(missing.locations[1].column, 2);
        assert_eq!(
            root.locations("不明", Some("other.bib"), 0),
            Err(Error::NotFound)
        );
        assert!(!root.search("不明", 1).unwrap()[0].usage.unwrap().declared);
    }

    #[test]
    fn reverse_index_scopes_duplicate_definitions_to_the_saved_root() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        fs::write(p.join("one.bib"), "@misc{same} @misc{same} @misc{unique}").unwrap();
        fs::write(p.join("two.bib"), "@misc{same}").unwrap();
        fs::write(
            p.join("book.tex"),
            r"\bibliography{one,two}\cite{same,unique}",
        )
        .unwrap();
        fs::write(
            p.join("note.tex"),
            r"\addbibresource{two.bib}\citep{same}\citet{same}",
        )
        .unwrap();
        let book = Manuscript::load(&p.join("book.tex")).unwrap();
        let note = Manuscript::load(&p.join("note.tex")).unwrap();
        let entries = book.search("same", 10).unwrap();
        assert_eq!(entries.len(), 3);
        for hit in entries {
            let usage = hit.usage.unwrap();
            assert!(usage.ambiguous);
            assert_eq!(usage.count, 1);
            let list = book.locations("same", Some(&hit.bib_file), 0).unwrap();
            assert_eq!(list.definitions, ["one.bib", "one.bib", "two.bib"]);
            assert_eq!(list.locations.len(), 1);
            assert_eq!(list.locations[0].file, "book.tex");
        }
        assert!(!book.usage("unique", "one.bib").ambiguous);
        assert_eq!(
            note.locations("same", Some("one.bib"), 0),
            Err(Error::NotFound)
        );
        assert_eq!(note.usage("same", "one.bib").count, 0);
        let list = note.locations("same", Some("two.bib"), 0).unwrap();
        assert_eq!(list.definitions, ["two.bib"]);
        assert_eq!(list.root, "note.tex");
        assert_eq!(list.locations.len(), 2);
        assert!(list.locations.iter().all(|s| s.file == "note.tex"));
    }

    #[test]
    fn reverse_index_pages_long_utf8_lines_without_losing_occurrences() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main.tex");
        let text = format!("first\r\n{}{}", "あ".repeat(100), r"\cite{海}".repeat(129));
        fs::write(&main, &text).unwrap();
        let paper = Manuscript::load(&main).unwrap();
        let first = paper.locations("海", None, 0).unwrap();
        let last = paper
            .locations("海", None, first.next_offset.unwrap())
            .unwrap();
        assert_eq!(first.locations.len() + last.locations.len(), 129);
        assert_eq!(last.next_offset, None);
        assert_eq!(first.locations[0].column, 107);
        assert!(first.locations[0].preview.starts_with('…'));
        assert!(first.locations[0].preview.contains(r"\cite{海}"));
        let range = &last.locations[0].range;
        assert_eq!(&text[range.start..range.end], "海");
        assert_eq!(range.end, text.len() - 1);
    }

    #[cfg(unix)]
    #[test]
    fn citations_do_not_follow_symlinks_or_escape_the_root() {
        let dir = paper();
        let root = dir.path();
        assert_eq!(
            resolve(root, "main.tex", "../outside", "bib").unwrap(),
            None
        );
        std::os::unix::fs::symlink(root.join("shared.bib"), root.join("linked.bib")).unwrap();
        assert_eq!(
            resolve(root, "main.tex", "linked", "bib"),
            Err(Error::OutsideWorkspace)
        );
    }
}
