use std::{collections::HashSet, fs::File, io::Read, path::{Path, PathBuf}, sync::Arc};

use fuzukue_proto::{SourceCardReference, SourceCardResources};
use fuzukue_view::{manuscript_bibitems, manuscript_resources};

pub(super) const WIRE_BUDGET: usize = 128 * 1024;
const FILE_LIMIT: u64 = 4 * 1024 * 1024;

pub(super) fn collect<'a>(
    root: &Path,
    build_bbl: Option<&Path>,
    repository: &Path,
    sources: impl IntoIterator<Item = (PathBuf, &'a str)>,
    mut watch: impl FnMut(&Path),
) -> Arc<SourceCardResources> {
    let mut resources = SourceCardResources::default();
    let mut declarations = Vec::new();
    let mut embedded = Vec::new();
    let mut maketitle = false;
    for (path, tex) in sources {
        let metadata = manuscript_resources(tex);
        maketitle |= metadata.maketitle;
        if path == root {
            resources.title = metadata.title.unwrap_or_default().to_owned();
            resources.author = metadata.author.unwrap_or_default().to_owned();
        }
        declarations.extend(metadata.bibliography.into_iter().map(|name| (path.clone(), name)));
        embedded.extend(manuscript_bibitems(tex));
    }

    if !maketitle || crate::bounded_json_len(&resources, WIRE_BUDGET / 8).is_none() {
        resources.title.clear();
        resources.author.clear();
    }
    let mut remaining = WIRE_BUDGET - crate::bounded_json_len(&resources, WIRE_BUDGET).unwrap_or_default();
    let mut seen = HashSet::new();
    let mut add = |entries: Vec<SourceCardReference>| {
        for entry in entries {
            if !seen.insert(entry.key.clone()) {
                continue;
            }
            if let Some(size) = crate::bounded_json_len(&entry, remaining.saturating_sub(1)) {
                remaining -= size + 1;
                resources.bibliography.push(entry);
            }
        }
    };

    let root_dir = root.parent().unwrap();
    let bbl = root.with_extension("bbl");
    let filename = bbl.file_name().unwrap();
    let builds = [root_dir.join("build").join(filename), root_dir.join("out").join(filename), bbl];
    let mut compiled = Vec::new();
    for path in build_bbl.into_iter().chain(builds.iter().map(PathBuf::as_path)) {
        let path = candidate(repository, path, &mut watch);
        if compiled.is_empty() {
            if let Some(tex) = path.as_deref().and_then(read) {
                compiled = manuscript_bibitems(&tex);
            }
        }
    }

    if !compiled.is_empty() {
        add(compiled);
    } else if !embedded.is_empty() {
        add(embedded);
    } else {
        let mut paths = HashSet::new();
        // Assign numbers in the order delivered, across all named .bib files.
        let mut keys = HashSet::new();
        for (source, name) in declarations {
            let name = Path::new(name);
            if !name.is_relative() || super::protected_path(name) {
                continue;
            }
            let name = if name.extension().is_some_and(|ext| ext == "bib") {
                name.to_owned()
            } else {
                let mut path = name.as_os_str().to_owned();
                path.push(".bib");
                PathBuf::from(path)
            };
            let found = [root_dir, source.parent().unwrap()].into_iter()
                .find_map(|dir| candidate(repository, &dir.join(&name), &mut watch));
            if let Some(bib) = found.filter(|path| paths.insert(path.clone()))
                .as_deref().and_then(read)
            {
                let entries = crate::references::bibliography::source_card_entries(&bib);
                let entries = entries.into_iter().filter_map(|(key, text)| {
                    if !keys.insert(key.clone()) {
                        return None;
                    }
                    Some(SourceCardReference { key, label: keys.len().to_string(), text })
                }).collect();
                add(entries);
            }
        }
    }
    Arc::new(resources)
}

pub(super) fn candidate(repository: &Path, path: &Path, watch: &mut impl FnMut(&Path)) -> Option<PathBuf> {
    let absolute = super::dependency_candidate(repository, path)?;
    let allowed = |path: &Path| {
        path.strip_prefix(repository).is_ok_and(|path| !super::protected_path(path))
    };
    watch(&absolute);
    let resolved = path.canonicalize().ok()?;
    if !allowed(&resolved) || !resolved.is_file() {
        return None;
    }
    if resolved != absolute {
        watch(&resolved);
    }
    Some(resolved)
}

pub(super) fn read(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    File::open(path).ok()?.take(FILE_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= FILE_LIMIT).then_some(())?;
    String::from_utf8(bytes).ok()
}


#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn prefers_bbl_and_falls_back_to_the_declared_bib() {
        let dir = tempfile::tempdir().unwrap();
        let repository = dir.path().canonicalize().unwrap();
        let root = repository.join("main.tex");
        let output = repository.join("build");
        let compiled = output.join("main.bbl");
        let bib = repository.join("catalog.bib");
        let source = r"\title{Sample Work}\author{A. Researcher}
\addbibresource{catalog.bib}
\begin{document}
\maketitle
A result \cite{key}.
\printbibliography
\end{document}";
        fs::write(&bib, "@book{key, title={From the database}, year={2026}}").unwrap();
        let mut watched = HashSet::new();
        let before_build = collect(&root, Some(&compiled), &repository, [(root.clone(), source)], |path| {
            watched.insert(path.to_owned());
        });
        assert_eq!(before_build.bibliography[0].label, "1");
        assert!(watched.contains(&compiled));
        fs::create_dir(&output).unwrap();
        fs::write(&compiled, r"\begin{thebibliography}{1}
\bibitem[Key]{key} From the compiled bibliography.
\end{thebibliography}").unwrap();
        let mut watched = HashSet::new();
        let from_build = collect(&root, Some(&compiled), &repository, [(root.clone(), source)], |path| {
            watched.insert(path.to_owned());
        });
        assert_eq!(from_build.title, "Sample Work");
        assert_eq!(from_build.author, "A. Researcher");
        assert_eq!(from_build.bibliography[0].label, "Key");
        assert!(from_build.bibliography[0].text.contains("compiled bibliography"));
        assert!(watched.contains(&compiled));

        fs::remove_file(&compiled).unwrap();
        let from_database = collect(&root, None, &repository, [(root.clone(), source)], |_| {});
        assert_eq!(from_database.bibliography[0].label, "1");
        assert_eq!(from_database.bibliography[0].text, "From the database. 2026");
    }
}
