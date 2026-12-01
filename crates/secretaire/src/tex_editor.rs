use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};
use fuzukue_cards::{DeckConfig, latex_book::{DocumentDependencies, document_dependencies}};
use fuzukue_proto::{ServerEvent, TexBuildStatus, TexDocument};

use crate::{Workspace, auto_paths, build, cancellation::Cancellation};

#[derive(Clone, Debug)]
pub(crate) struct Document {
    pub(crate) root: PathBuf,
    pub(crate) pdf: PathBuf,
    entry: Option<(PathBuf, Option<PathBuf>)>,
}

impl Document {
    fn standalone(root: PathBuf) -> Self {
        let pdf = root.with_file_name("build").join(root.file_name().unwrap()).with_extension("pdf");
        Self { root, pdf, entry: None }
    }

    fn info(&self, project: &Path) -> TexDocument {
        let adjacent = self.root.with_extension("pdf");
        let existing = [&self.pdf, &adjacent].into_iter()
            .take(if self.entry.is_some() { 1 } else { 2 })
            .find(|path| inside(project, project, path).is_some());
        TexDocument {
            root: path_string(&self.root),
            pdf: path_string(&self.pdf),
            existing_pdf: existing.map(|path| path_string(path)),
            deck: self.entry.as_ref().map(|(deck, _)| path_string(deck)),
        }
    }
}

fn path_string(path: &Path) -> String {
    if path.as_os_str().is_empty() { ".".into() } else { path.to_string_lossy().into_owned() }
}

pub(crate) fn is_source(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
        ["tex", "bib", "sty", "cls"].iter().any(|kind| ext.eq_ignore_ascii_case(kind))
    })
}

pub(crate) fn is_tex(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("tex"))
}

fn inside(project: &Path, base: &Path, path: &Path) -> Option<PathBuf> {
    let absolute = base.join(path).canonicalize().ok()?;
    let relative = absolute.strip_prefix(project).ok()?;
    if !absolute.is_file() || relative.starts_with("threads") || auto_paths::excluded(project, &absolute) {
        return None;
    }
    Some(relative.to_owned())
}

fn input_path(project: &Path, base: &Path, name: &str, extension: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    inside(project, base, path).or_else(|| {
        let implicit = format!("{name}.{extension}");
        inside(project, base, Path::new(&implicit))
    }).filter(|path| is_source(path))
}

fn reads(
    project: &Path, root: &Path, target: &Path,
    parsed: &mut HashMap<PathBuf, DocumentDependencies>,
) -> bool {
    let root_dir = project.join(root.parent().unwrap_or(Path::new("")));
    let mut stack = vec![root.to_owned()];
    let mut visited = HashSet::new();
    while let Some(path) = stack.pop() {
        if path == target {
            return true;
        }
        if !visited.insert(path.clone()) {
            continue;
        }
        let local = project.join(path.parent().unwrap_or(Path::new("")));
        let dependencies = parsed.entry(path.clone()).or_insert_with(|| read_inputs(project, &path));
        for (name, extension) in &dependencies.inputs {
            // TeX runs in the document's working directory.
            if let Some(input) = input_path(project, &root_dir, name, extension)
                .or_else(|| input_path(project, &local, name, extension))
            {
                stack.push(input);
            }
        }
    }
    false
}

fn read_inputs(project: &Path, path: &Path) -> DocumentDependencies {
    std::fs::read_to_string(project.join(path)).ok()
        .map(|tex| document_dependencies(&tex)).unwrap_or_default()
}

fn declared(project: &Path) -> Vec<Document> {
    let mut documents = Vec::new();
    for deck in auto_paths::deck_roots(project).filter(|deck| !deck.starts_with(project.join("threads"))) {
        let Ok(cfg) = DeckConfig::read_in_workspace(&deck, project) else { continue };
        let Some(build) = cfg.meta.build else { continue };
        let Ok(relative) = deck.strip_prefix(project) else { continue };
        let entries = build.entries.iter().map(|entry| (entry.tex_root.clone(), entry.pdf()));
        let legacy = build.tex_root.iter().filter_map(|root| {
            Some((root.clone(), Path::new("build").join(root.file_name()?).with_extension("pdf")))
        });
        for (entry, pdf) in entries.chain(legacy) {
            if let Some(root) = inside(project, &deck, &entry).filter(|root| root.starts_with(relative)) {
                documents.push(Document { root, pdf: relative.join(pdf), entry: Some((relative.into(), Some(entry))) });
            }
        }
    }
    documents
}

fn root_directive(tex: &str) -> Option<&str> {
    tex.lines().find_map(|line| {
        let (key, value) = line.trim_start().strip_prefix('%')?.trim_start().strip_prefix('!')?.split_once('=')?;
        let mut words = key.split_whitespace();
        (words.next()?.eq_ignore_ascii_case("tex")
            && words.next()?.eq_ignore_ascii_case("root") && words.next().is_none())
            .then(|| value.trim().trim_matches('"'))
    })
}

fn resolve(project: &Path, requested: &str) -> Result<Vec<Document>> {
    let path = Path::new(requested);
    ensure!(path.is_relative() && is_source(path), "Expected a workspace TeX source");
    let project = &project.canonicalize()?;
    let source = inside(project, project, path).context("TeX source is outside the workspace or missing")?;
    let mut documents = declared(project);
    documents.sort_by(|a, b| a.root.cmp(&b.root));
    documents.dedup_by(|a, b| a.root == b.root);
    let exact: Vec<_> = documents.iter().filter(|doc| doc.root == source).cloned().collect();
    if !exact.is_empty() {
        return Ok(exact);
    }
    let tex = std::fs::read_to_string(project.join(&source))?;
    if let Some(name) = root_directive(&tex) {
        let mut seen = HashSet::from([source.clone()]);
        let mut previous = source.clone();
        let mut name = name.to_owned();
        loop {
            let base = project.join(previous.parent().unwrap());
            let root = input_path(project, &base, &name, "tex")
                .filter(|root| is_tex(root))
                .with_context(|| format!("TeX root is outside the workspace or missing: {name}"))?;
            ensure!(seen.insert(root.clone()), "TeX root directives form a cycle");
            if let Some(doc) = documents.iter().find(|doc| doc.root == root) {
                return Ok(vec![doc.clone()]);
            }
            let contents = std::fs::read_to_string(project.join(&root))?;
            if let Some(next) = root_directive(&contents) {
                name = next.to_owned();
                previous = root;
            } else {
                let document = document_dependencies(&contents);
                ensure!(document.has_body || document.has_class, "TeX root has no document body or class: {}", root.display());
                return Ok(vec![Document::standalone(root)]);
            }
        }
    }
    let document = document_dependencies(&tex);
    if is_tex(&source) && document.has_body {
        return Ok(vec![Document::standalone(source)]);
    }
    let class_only_source = is_tex(&source) && document.has_class;
    let mut parsed = HashMap::from([(source.clone(), document)]);
    let mut candidates: Vec<_> = documents.into_iter()
        .filter(|doc| reads(project, &doc.root, &source, &mut parsed))
        .collect();
    let mut class_only = Vec::new();
    for entry in walkdir::WalkDir::new(project).into_iter().filter_entry(|entry| {
        !entry.path().starts_with(project.join("threads"))
            && !auto_paths::excluded(project, entry.path())
            && entry.file_name() != "build"
    }).filter_map(Result::ok) {
        if !entry.file_type().is_file() || !is_tex(entry.path()) {
            continue;
        }
        let root = entry.path().strip_prefix(project)?.to_owned();
        if root == source || candidates.iter().any(|doc| doc.root == root) {
            continue;
        }
        let document = parsed.entry(root.clone()).or_insert_with(|| read_inputs(project, &root));
        let has_body = document.has_body;
        if (has_body || document.has_class) && reads(project, &root, &source, &mut parsed) {
            let matching = if has_body { &mut candidates } else { &mut class_only };
            matching.push(Document::standalone(root));
        }
    }
    if candidates.is_empty() {
        // Keep malformed roots editable, with their scan or build diagnostics.
        if class_only_source {
            candidates.push(Document::standalone(source));
        } else {
            candidates = class_only;
        }
    }
    candidates.sort_by(|a, b| a.root.cmp(&b.root));
    Ok(candidates)
}

fn card_links(project: &Path, requested: &str, roots: &[Document]) -> Vec<fuzukue_proto::TexCardLink> {
    use fuzukue_proto::TexCardLink;

    let Ok(project) = project.canonicalize() else { return Vec::new() };
    let Some(source) = inside(&project, &project, Path::new(requested)) else { return Vec::new() };
    let mut decks: Vec<_> = project.join(&source).ancestors().skip(1)
        .take_while(|deck| deck.starts_with(&project))
        .filter(|deck| auto_paths::is_deck(deck)).map(Path::to_owned).collect();
    decks.extend(roots.iter().filter_map(|doc| doc.entry.as_ref().map(|(deck, _)| project.join(deck))));
    // Imported sources may live beside their deck. Consider only decks whose
    // configured manuscript directory contains this file; the hash still
    // validates each individual range.
    let absolute_source = project.join(&source);
    for deck in auto_paths::deck_roots(&project)
        .filter(|deck| !deck.starts_with(project.join("threads")) && !decks.contains(deck))
        .collect::<Vec<_>>()
    {
        let Ok(cfg) = DeckConfig::read_in_workspace(&deck, &project) else { continue };
        if cfg.meta.manuscript_main.and_then(|main| inside(&project, &deck, &main))
            .is_some_and(|main| absolute_source.starts_with(project.join(main.parent().unwrap())))
        {
            decks.push(deck);
        }
    }
    decks.sort();
    decks.dedup();
    let mut links = Vec::new();
    for deck in decks {
        let Ok(cfg) = DeckConfig::read_in_workspace(&deck, &project) else { continue };
        let Ok(graph) = fuzukue_cards::Graph::load_cards_scoped(&deck, &cfg.dirs, Some(&project)) else { continue };
        let deck_path = path_string(deck.strip_prefix(&project).unwrap());
        for card in graph.cards.values() {
            let mut add = |lines| links.push(TexCardLink {
                deck: deck_path.clone(), card: card.id.clone(), title: card.title.clone(), lines,
            });
            if card.tex.iter().chain(std::iter::once(&card.path))
                .any(|path| inside(&project, &deck, path).as_ref() == Some(&source))
            {
                add(None);
            }
            for range in crate::cards::tex_card_ranges(&project, &deck, cfg.meta.manuscript_main.as_deref(), card) {
                if Path::new(&range.path) == source {
                    add(Some((range.first, range.last)));
                }
            }
        }
    }
    links
}

#[derive(Default)]
pub(crate) struct Jobs {
    pending: Mutex<HashMap<PathBuf, Option<Document>>>,
    choices: Mutex<()>,
    resolved: Mutex<HashMap<String, Document>>,
    source_saves: Mutex<HashMap<PathBuf, (std::time::SystemTime, u64, std::time::Instant)>>,
}

impl Jobs {
    pub(crate) fn record_saved_source(&self, path: &Path, metadata: std::fs::Metadata) {
        if !is_source(path) {
            return;
        }
        let Ok(modified) = metadata.modified() else { return };
        let now = std::time::Instant::now();
        let mut saves = self.source_saves.lock().unwrap();
        saves.retain(|_, (_, _, time)| now.duration_since(*time).as_secs() < 10);
        saves.insert(path.to_owned(), (modified, metadata.len(), now));
    }

    pub(crate) fn handles_source_save(&self, path: &Path) -> bool {
        let saves = self.source_saves.lock().unwrap();
        let Some((modified, bytes, time)) = saves.get(path) else { return false };
        time.elapsed().as_secs() < 10 && std::fs::metadata(path).is_ok_and(|metadata| {
            metadata.len() == *bytes && metadata.modified().is_ok_and(|current| current == *modified)
        })
    }

    fn enqueue(&self, document: Document) -> bool {
        let mut pending = self.pending.lock().unwrap();
        let existing = pending.insert(document.pdf.clone(), Some(document));
        existing.is_none()
    }

    fn next(&self, pdf: &Path) -> Option<Document> {
        let mut pending = self.pending.lock().unwrap();
        let next = pending.get_mut(pdf)?.take();
        if next.is_none() {
            pending.remove(pdf);
        }
        next
    }

    fn remember_documents(&self, path: String, documents: &mut Vec<Document>) {
        let mut known = self.resolved.lock().unwrap();
        match documents.as_slice() {
            [document] => { known.insert(path, document.clone()); }
            [] => {
                // A broken preamble can remove the document class. A source
                // already opened as the root can still be built and diagnosed.
                if let Some(root) = known.get(&path).filter(|doc| doc.root == Path::new(&path)) {
                    documents.push(root.clone());
                } else {
                    known.remove(&path);
                }
            }
            _ => { known.remove(&path); }
        }
    }

    fn select(&self, state: &Path, path: &str, roots: &mut Vec<Document>, selected: Option<&str>) -> Result<()> {
        if roots.len() < 2 && selected.is_none() {
            return Ok(());
        }
        let _guard = self.choices.lock().unwrap();
        let destination = state.join("tex-roots.json");
        let mut choices: HashMap<String, String> = match std::fs::read(&destination) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
            Err(error) => return Err(error.into()),
        };
        if let Some(selected) = selected {
            ensure!(roots.iter().any(|doc| path_string(&doc.root) == selected), "TeX root is no longer a candidate");
            choices.insert(path.to_owned(), selected.to_owned());
            let file = tempfile::NamedTempFile::new_in(state)?;
            serde_json::to_writer(file.as_file(), &choices)?;
            file.persist(destination)?;
        }
        if let Some(choice) = choices.get(path) {
            if let Some(index) = roots.iter().position(|doc| path_string(&doc.root) == *choice) {
                let chosen = roots.swap_remove(index);
                *roots = vec![chosen];
            }
        }
        Ok(())
    }
}

impl Workspace {
    pub(crate) async fn tex_documents(self: &Arc<Self>, path: String, selected: Option<String>) -> Result<Vec<Document>> {
        let app = self.clone();
        tokio::task::spawn_blocking(move || {
            let started = std::time::Instant::now();
            let result = resolve(&app.project_dir, &path);
            crate::workspace_switch::phase("tex_root_detection", started);
            let mut roots = result?;
            app.builds.tex.select(&app.state_dir, &path, &mut roots, selected.as_deref())?;
            app.builds.tex.remember_documents(path, &mut roots);
            Ok(roots)
        }).await?
    }

    pub(crate) async fn resolve_tex(self: &Arc<Self>, request: u64, path: String, selected: Option<String>) -> ServerEvent {
        let (roots, message) = match self.tex_documents(path.clone(), selected).await {
            Ok(roots) => (roots, None),
            Err(error) => (Vec::new(), Some(format!("{error:#}"))),
        };
        let project = self.project_dir.clone();
        let (roots, cards) = tokio::task::spawn_blocking(move || {
            let started = std::time::Instant::now();
            let cards = card_links(&project, &path, &roots);
            let roots = roots.iter().map(|doc| doc.info(&project)).collect();
            crate::workspace_switch::phase("tex_card_links_and_pdf_metadata", started);
            (roots, cards)
        }).await.unwrap_or_default();
        ServerEvent::TexResolved { request, roots, message, cards }
    }

    pub(crate) fn queue_tex_build(self: &Arc<Self>, document: Document) {
        let pdf = document.pdf.clone();
        if !self.builds.tex.enqueue(document) {
            return;
        }
        let app = self.clone();
        tokio::spawn(async move {
            loop {
                let _serial = app.builds.serial.lock().await;
                let Some(document) = app.builds.tex.next(&pdf) else { break };
                let root = path_string(&document.root);
                app.hub.publish(ServerEvent::TexBuild { root: root.clone(), status: TexBuildStatus::Building });
                let result = match app.admit_work("TeX document build") {
                    Ok(_work) => {
                        let cancel = Cancellation::default();
                        if let Some((deck, entry)) = document.entry {
                            app.finish_build_entry(&app.front.default_folder().root, deck.to_string_lossy().into_owned(), entry.as_deref(), &cancel, false).await
                        } else {
                            build::build_tex_document(&app.project_dir, &document.root, &document.pdf, &cancel).await
                        }
                    }
                    Err(error) => Err(error),
                };
                app.hub.publish(ServerEvent::TexBuild { root, status: build_status(&result) });
            }
        });
    }
}


pub(crate) fn build_status(result: &Result<build::Built>) -> TexBuildStatus {
    match result {
        Ok(built) if built.ok => TexBuildStatus::Built {
            pdf: built.pdf.clone(), tool: built.tool.map(str::to_owned),
        },
        Ok(built) => TexBuildStatus::Failed {
            message: built.log.clone(),
            diagnostics: built.tex_diagnostics.clone(),
            log: built.log_path.clone(),
        },
        Err(error) => TexBuildStatus::Failed {
            message: format!("{error:#}"), diagnostics: Vec::new(), log: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    fn roots(project: &Path, path: &str) -> Vec<PathBuf> {
        resolve(project, path).unwrap().into_iter().map(|doc| doc.root).collect()
    }

    #[test]
    fn resolves_root_directive_and_transitive_dependencies() {
        let dir = TestDir::new();
        dir.write("book/main.tex", r"\documentclass{local}\input{parts/outer}");
        dir.write("book/parts/outer.tex", r"\include{parts/inner}");
        dir.write("book/parts/inner.tex", r"\addbibresource{refs.bib}");
        dir.write("book/refs.bib", "");
        dir.write("book/local.cls", r"\RequirePackage{local-extra}");
        dir.write("book/local-extra.sty", "");
        dir.write("book/other.tex", r"\documentclass{article}");
        dir.write("book/parts/standalone.tex", "% !TeX root = ../main.tex\n\\documentclass{article}");
        for file in [
            "book/main.tex", "book/parts/inner.tex", "book/refs.bib",
            "book/local.cls", "book/local-extra.sty", "book/parts/standalone.tex",
        ] {
            assert_eq!(roots(dir.path(), file), [PathBuf::from("book/main.tex")], "{file}");
        }
        dir.write("book/parts/invalid.tex", "% !TEX root = ../missing.tex\n");
        assert!(resolve(dir.path(), "book/parts/invalid.tex").is_err());
        dir.write("book/parts/cycle.tex", "% !TEX root = cycle.tex\n");
        assert!(resolve(dir.path(), "book/parts/cycle.tex").is_err());
        dir.write("book/parts/unused.tex", "% \\documentclass{article}\n");
        assert!(roots(dir.path(), "book/parts/unused.tex").is_empty());
    }

    #[test]
    fn honors_root_directives_and_preserves_the_declared_entry_pdf() {
        let dir = TestDir::new();
        dir.write("paper/deck.toml", "[[build.entries]]\ntex_root = 'manuscript/main.tex'\n");
        dir.write("paper/manuscript/main.tex", r"\documentclass{article}\begin{document}\input{chapter}\end{document}");
        dir.write("paper/manuscript/other.tex", r"\documentclass{article}\begin{document}\input{chapter}\end{document}");
        dir.write("paper/manuscript/chapter.tex", "% !TEX root = other.tex\n");
        assert_eq!(roots(dir.path(), "paper/manuscript/chapter.tex"), [PathBuf::from("paper/manuscript/other.tex")]);
        dir.write("paper/manuscript/chapter.tex", "An included chapter.\n");
        assert_eq!(roots(dir.path(), "paper/manuscript/chapter.tex"),
            [PathBuf::from("paper/manuscript/main.tex"), PathBuf::from("paper/manuscript/other.tex")]);
        let doc = resolve(dir.path(), "paper/manuscript/main.tex").unwrap().remove(0);
        assert_eq!(doc.root, Path::new("paper/manuscript/main.tex"));
        assert_eq!(doc.pdf, Path::new("paper/build/entries/manuscript/main.pdf"));
        assert!(doc.info(dir.path()).existing_pdf.is_none());
        dir.write("paper/build/entries/manuscript/main.pdf", "%PDF-1.7");
        assert_eq!(doc.info(dir.path()).existing_pdf.as_deref(), doc.pdf.to_str());
    }

    #[test]
    fn resolves_the_writing_tree_even_with_a_deck_and_generated_master() {
        use sha2::{Digest, Sha256};

        let dir = TestDir::new();
        let root = "writing/topic/main.tex";
        let section = "writing/topic/section.tex";
        let preamble = "writing/topic/preamble.tex";
        let statement = "papers/topic/cards/result/statement.tex";
        let proof = "papers/topic/cards/result/proof.tex";
        let generated = "papers/topic/build/paper.tex";
        dir.write("papers/topic/deck.toml",
            "kind = 'book'\nmanuscript_main = '../../writing/topic/main.tex'\n");
        dir.write("papers/topic/structure.yaml", "title: Topic\nsections: []\n");
        let hash = format!("{:x}", Sha256::digest(b"A manuscript result.\n"));
        dir.write("papers/topic/cards/result/card.md", &format!(
            "---\nid: result\nkind: lemma\ntitle: A result\nsource: 'section.tex:1-1'\nsource_sha256:\n  'section.tex:1-1': '{hash}'\n---\n"
        ));
        dir.write(root, r"\input{preamble}\begin{document}\input{section}\end{document}");
        dir.write(section, "A manuscript result.\n");
        dir.write(preamble, r"\documentclass{article}\newcommand{\sample}{Sample}");
        dir.write(statement, "A folder statement.\n");
        dir.write(proof, "A folder proof.\n");
        dir.write(generated, r"\documentclass{article}\begin{document}\input{../cards/result/statement}\input{../cards/result/proof}\input{../../../writing/topic/section}\end{document}");
        dir.write("papers/topic/build/paper.pdf", "%PDF-1.7");

        for file in [root, preamble, section] {
            assert_eq!(roots(dir.path(), file), [PathBuf::from(root)], "{file}");
        }
        for file in [statement, proof] {
            assert!(roots(dir.path(), file).is_empty(), "{file}");
            assert_eq!(card_links(dir.path(), file, &[])[0].card, "result");
        }
        let docs = resolve(dir.path(), section).unwrap();
        let links = card_links(dir.path(), section, &docs);
        assert_eq!(links[0].deck, "papers/topic");
        assert_eq!(links[0].lines, Some((1, 1)));
        let master = resolve(dir.path(), generated).unwrap().remove(0);
        assert_eq!(master.root, Path::new(generated));
        assert_eq!(master.info(dir.path()).existing_pdf.as_deref(), Some("papers/topic/build/paper.pdf"));
    }

    #[test]
    fn remembers_a_choice_and_never_picks_an_ambiguous_root_implicitly() {
        let dir = TestDir::new();
        let state = TestDir::new();
        dir.write("one.tex", r"\documentclass{article}\input{chapter}");
        dir.write("two.tex", r"\documentclass{book}\input{chapter}");
        dir.write("chapter.tex", "");
        let all = resolve(dir.path(), "chapter.tex").unwrap();
        assert_eq!(all.len(), 2);
        let jobs = Jobs::default();
        let mut candidates = all.clone();
        jobs.select(state.path(), "chapter.tex", &mut candidates, None).unwrap();
        assert_eq!(candidates.len(), 2);
        jobs.select(state.path(), "chapter.tex", &mut candidates, Some("two.tex")).unwrap();
        assert_eq!(candidates[0].root, Path::new("two.tex"));
        let mut candidates = all;
        Jobs::default().select(state.path(), "chapter.tex", &mut candidates, None).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].root, Path::new("two.tex"));
    }

    #[test]
    fn links_folder_parts_and_only_current_imported_ranges() {
        use sha2::{Digest, Sha256};

        let dir = TestDir::new();
        dir.write("deck/deck.toml", "kind = 'book'\nmanuscript_main = 'source/main.tex'\n");
        dir.write("deck/source/main.tex", r"\documentclass{book}\input{chapter}");
        dir.write("deck/source/chapter.tex", "Intro.\nA result.\n");
        dir.write("deck/cards/explicit/card.md", "---\nid: explicit\nkind: lemma\ntitle: Exact file\n---\n");
        dir.write("deck/cards/explicit/statement.tex", "A folder card.\n");
        let hash = format!("{:x}", Sha256::digest(b"A result.\n"));
        dir.write("deck/cards/imported.md", &format!(
            "---\nid: imported\nkind: lemma\ntitle: Imported range\nsource: 'chapter.tex:2-2'\nsource_sha256:\n  'chapter.tex:2-2': '{hash}'\n---\n"
        ));
        let folder = card_links(dir.path(), "deck/cards/explicit/statement.tex", &[]);
        assert_eq!(folder.len(), 1);
        assert_eq!((folder[0].card.as_str(), folder[0].lines), ("explicit", None));
        let imported = card_links(dir.path(), "deck/source/chapter.tex", &[]);
        assert_eq!(imported.len(), 1);
        assert_eq!((imported[0].card.as_str(), imported[0].lines), ("imported", Some((2, 2))));
        dir.write("deck/source/chapter.tex", "Intro.\nA different result.\n");
        assert!(card_links(dir.path(), "deck/source/chapter.tex", &[]).is_empty());
    }

    #[tokio::test]
    async fn standalone_build_retains_pdf_and_records_first_source_error() {
        if std::process::Command::new("latexmk").arg("-v").output().is_err()
            || std::process::Command::new("pdflatex").arg("--version").output().is_err()
        {
            return;
        }
        let dir = TestDir::new();
        dir.write("book/main.tex", "\\documentclass{article}\n\\begin{document}\nA draft.\n\\end{document}\n");
        let doc = resolve(dir.path(), "book/main.tex").unwrap().remove(0);
        let cancel = Cancellation::default();
        let built = build::build_tex_document(dir.path(), &doc.root, &doc.pdf, &cancel).await.unwrap();
        assert!(built.ok, "{}", built.log);
        let path = dir.path().join(&doc.pdf);
        let previous = std::fs::read(&path).unwrap();
        dir.write("book/main.tex", "\\documentclass{article}\n\\begin{document}\n\\unknownCommand\n\\end{document}\n");
        let failed = build::build_tex_document(dir.path(), &doc.root, &doc.pdf, &cancel).await.unwrap();
        assert!(!failed.ok);
        assert_eq!(std::fs::read(path).unwrap(), previous);
        assert_eq!(failed.tex_diagnostics.first().map(|error| (error.path.as_str(), error.line)), Some(("book/main.tex", 3)));
        assert!(dir.path().join(failed.log_path.unwrap()).is_file());
    }

    #[test]
    fn coalesces_saves_before_start_and_during_a_build() {
        let jobs = Jobs::default();
        let book = Document::standalone("book.tex".into());
        let other = Document::standalone("other.tex".into());
        assert!(jobs.enqueue(book.clone()));
        assert!(!jobs.enqueue(book.clone()));
        assert_eq!(jobs.next(&book.pdf).unwrap().root, book.root);
        assert!(!jobs.enqueue(book.clone()));
        assert!(!jobs.enqueue(book.clone()));
        assert!(jobs.enqueue(other.clone()));
        assert_eq!(jobs.next(&book.pdf).unwrap().root, book.root);
        assert!(jobs.next(&book.pdf).is_none());
        assert_eq!(jobs.next(&other.pdf).unwrap().root, other.root);
        assert!(jobs.enqueue(book));
    }
}
