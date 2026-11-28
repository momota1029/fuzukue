use fuzukue_cards::{latex_book::{manuscript_sources, Engine}, ManuscriptEntry};

use super::*;

const MAX_TEX_SCAN: u64 = 8 * 1024 * 1024;

#[derive(Serialize)]
struct DeckConfig<'a> {
    kind: &'static str,
    title: &'a str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    dirs: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    structure: Option<PathBuf>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    outputs: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    build: Option<BuildConfig>,
    #[serde(flatten)]
    metadata: &'a review::Metadata,
}

#[derive(Serialize)]
struct BuildConfig {
    auto: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    tex_root: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    engine: Option<Engine>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    entries: Vec<ManuscriptEntry>,
}

struct Paper<'a> {
    root: &'a Path,
    project: PathBuf,
    title: String,
    deck: PathBuf,
    sources: Vec<(&'a Path, PathBuf)>,
    roots: Vec<(&'a Path, ManuscriptEntry)>,
    variants: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
    structure: Option<PathBuf>,
    outline: bool,
}

fn has_parent(path: &Path, test: impl Fn(&str) -> bool) -> bool {
    components(path.parent().unwrap()).filter_map(OsStr::to_str).any(test)
}

fn artifact_dir(name: &str) -> bool {
    matches!(name, "build" | "output")
}

fn manuscript_source(path: &Path) -> bool {
    if has_parent(path, |part| artifact_dir(part) || matches!(part,
        "reference" | "references" | "reading" | "review" | "reviews" | "review-frozen" | "skills"
    )) {
        return false;
    }
    let name = path.file_name().unwrap().to_str().unwrap();
    let card_data = has_parent(path, |part| part == "cards");
    let harness_data = has_parent(path, |part| part.starts_with("harness"));
    ["tex", "bib", "sty", "cls", "bst", "bbx", "cbx", "png", "jpg", "jpeg", "eps", "svg", "tif", "tiff", "webp"]
        .iter().any(|ext| extension(path, ext))
        || (card_data || harness_data) && ["md", "yml", "yaml", "toml", "json"]
            .iter().any(|ext| extension(path, ext))
        || matches!(name, "structure.yaml" | "structure.yml" | "dependencies.yaml" | "dependencies.yml" | "planned.md")
}

fn engine(tex: &str, class: Option<&str>) -> Option<Engine> {
    let language = class.filter(|class| class.starts_with("js") || class.starts_with("j"))
        .map(|_| "ja");
    Engine::detect(tex, language).ok()
}

pub(super) fn local_path(base: &Path, path: &Path) -> Option<PathBuf> {
    let mut result = base.to_owned();
    for part in path.components() {
        match part {
            Component::Normal(part) => result.push(part),
            Component::CurDir => {}
            Component::ParentDir if result.pop() => {}
            _ => return None,
        }
    }
    Some(result)
}

fn detect_entries<'a>(
    source: &OwnedFd, root: &Path, paths: &[&'a Path], has_cards: bool, plan: &mut Plan,
) -> Result<Vec<(&'a Path, Option<Engine>)>> {
    let mut mains = Vec::new();
    let mut top = Vec::new();
    let mut included = BTreeSet::new();
    for &path in paths.iter().filter(|path| extension(path, "tex") && !has_parent(path, |part| part == "cards")) {
        let mut content = Vec::new();
        regular_file(source, &root.join(path))?.take(MAX_TEX_SCAN + 1).read_to_end(&mut content)?;
        if content.len() as u64 > MAX_TEX_SCAN {
            plan.warnings.push(LocalizedMessage::new("tolab-tex-scan-limit", [("path", format!("{:?}", root.join(path)))]));
            continue;
        }
        let tex = String::from_utf8_lossy(&content);
        let (class, inputs) = manuscript_sources(&tex);
        for input in inputs {
            for base in [path.parent().unwrap(), Path::new("")] {
                if let Some(mut target) = local_path(base, Path::new(input)) {
                    if target.extension().is_none() {
                        target.set_extension("tex");
                    }
                    if target != path {
                        included.insert(target);
                    }
                }
            }
        }
        if class.is_some() {
            mains.push((path, engine(&tex, class)));
        } else if path.parent() == Some(Path::new("")) {
            top.push(path);
        }
    }
    mains.retain(|(path, _)| !included.contains(*path));
    mains.sort_by_key(|(path, _)| (path.components().count(), *path));
    // Retain the legacy loose-manuscript convention for one unclassified root.
    if mains.is_empty() && !has_cards {
        if let [path] = top.as_slice() {
            if !included.contains(*path) {
                mains.push((path, None));
                plan.warnings.push(LocalizedMessage::new("tolab-legacy-entry", [("path", format!("{:?}", root.join(path)))]));
            }
        }
    }
    Ok(mains)
}

fn choose_sources<'a>(
    source: &OwnedFd, source_path: &Path, files: &[&'a Path], root: &'a Path,
    names: &mut BTreeSet<String>, plan: &mut Plan,
) -> Result<Option<Paper<'a>>> {
    let project = if root.as_os_str().is_empty() { Path::new(".") } else { root };
    let title = nfc(root.file_name().or_else(|| source_path.file_name())
        .and_then(OsStr::to_str).context(crate::l10n::cli_text("tolab-source-name"))?);
    let local: Vec<_> = files.iter().filter_map(|path| path.strip_prefix(root).ok()).collect();
    let variants: BTreeSet<_> = local.iter().filter_map(|path| {
        let mut parts = components(path);
        let first = parts.next()?.to_str()?;
        (first.starts_with("harness")
            && matches!(parts.next()?.to_str()?, "harness.toml" | "cards" | "structure.yaml" | "structure.yml"))
            .then(|| PathBuf::from(first))
    }).collect();
    let mut paths: Vec<_> = local.iter().copied()
        .filter(|path| !review::is_material(path) && manuscript_source(path)).collect();
    let has_cards = paths.iter().any(|path| path.starts_with("cards"));
    let structure = ["structure.yaml", "structure.yml"].into_iter()
        .map(Path::new).find(|path| paths.contains(path));
    let mains = detect_entries(source, root, &paths, has_cards || !variants.is_empty(), plan)?;
    let has_pdf = local.iter().any(|path| extension(path, "pdf") && !review::is_material(path)
        && (path.parent() == Some(Path::new("")) || has_parent(path, artifact_dir)));
    let outline = !root.as_os_str().is_empty() && local.contains(&Path::new("OUTLINE.md"));
    if outline {
        paths.push(Path::new("OUTLINE.md"));
    }
    let has_metadata = local.iter().any(|path| *path == Path::new("meta.toml") || review::is_material(path));
    if mains.is_empty() && variants.is_empty() && !has_cards && structure.is_none()
        && !has_pdf && !outline && !has_metadata
    {
        plan.warnings.push(LocalizedMessage::new("tolab-ambiguous-manuscript", [("project", format!("{project:?}"))]));
        return Ok(None);
    }

    // Graphics included by a source may themselves be PDFs. Keep their paths.
    paths.extend(local.into_iter().filter(|path| extension(path, "pdf") && !review::is_material(path)
        && path.parent() != Some(Path::new(""))
        && !has_parent(path, |part| artifact_dir(part) || matches!(part, "reference" | "references" | "review" | "reviews"))
        && !path.parent().is_some_and(|parent| parent.ends_with("paper"))));
    if let Some((a, b)) = aliased_paths(&paths) {
        plan.warnings.push(LocalizedMessage::new("tolab-aliased-manuscript", [
            ("project", format!("{project:?}")), ("a", format!("{a:?}")), ("b", format!("{b:?}"))
        ]));
        return Ok(None);
    }
    let (name, reason) = deck_name(&title, project, names);
    let deck = Path::new("papers").join(name);
    if let Some(reason) = reason {
        plan.warnings.push(LocalizedMessage::new(reason, [
            ("project", format!("{project:?}")), ("deck", format!("{deck:?}")), ("title", format!("{title:?}"))
        ]));
    }
    let mut occupied: BTreeSet<_> = paths.iter().map(|p| name_key(text(p))).collect();
    let mut roots = Vec::new();
    let mut renamed = BTreeMap::new();
    let mut entry_outputs = BTreeSet::new();
    for (path, engine) in mains {
        let filename = path.file_name().unwrap().to_str().unwrap();
        let target = Path::new("source").join(path);
        let acceptable = path.extension() == Some(OsStr::new("tex"))
            && crate::build::latexmk_accepts_root_name(filename)
            && entry_outputs.insert(name_key(text(&target.with_extension("pdf"))));
        let tex_root = if acceptable {
            target
        } else {
            let hash = digest(nfc(text(&root.join(path))).as_bytes());
            let base = format!("tolab-root-{}", &hash[..16]);
            let alias = (0..).map(|i| if i == 0 { format!("{base}.tex") } else { format!("{base}-{i}.tex") })
                .map(|name| path.with_file_name(name))
                .find(|name| occupied.insert(name_key(text(name)))).unwrap();
            plan.warnings.push(LocalizedMessage::new("tolab-aliased-tex-root", [
                ("path", format!("{:?}", root.join(path))), ("name", format!("{alias:?}"))
            ]));
            let target = Path::new("source").join(alias);
            entry_outputs.insert(name_key(text(&target.with_extension("pdf"))));
            renamed.insert(path, target.clone());
            target
        };
        roots.push((path, ManuscriptEntry { tex_root, engine }));
    }
    let sources = paths.into_iter().map(|path| {
        let target = renamed.remove(path).unwrap_or_else(|| Path::new("source").join(path));
        (path, target)
    }).collect();
    Ok(Some(Paper {
        root, project: project.to_owned(), title, deck, sources, roots,
        variants: variants.into_iter().collect(),
        dirs: if has_cards { vec!["source/cards".into()] } else { Vec::new() },
        structure: structure.map(|path| Path::new("source").join(path)),
        outline,
    }))
}

fn pdf_key(name: &str) -> String {
    name_key(name).replace('_', "-")
}

fn suffix<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    let suffix = name.strip_prefix(prefix)?;
    (suffix.is_empty() || suffix.starts_with(['-', '.'])).then_some(suffix)
}

fn global_pdf_owner(path: &Path, papers: &[Paper<'_>], plan: &mut Plan) -> Option<usize> {
    let name = pdf_key(stem(path));
    let mut matches: Vec<_> = papers.iter().enumerate().filter_map(|(index, paper)| {
        let title = pdf_key(&paper.title);
        let family = suffix(&name, &title).map(|_| title.len());
        let exact = paper.roots.iter().any(|(path, _)| pdf_key(stem(path)) == name);
        (family.is_some() || exact).then_some(((family, exact), index))
    }).collect();
    matches.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let &((family, exact), index) = matches.first()?;
    if matches.get(1).is_some_and(|&(score, _)| score == (family, exact)) {
        plan.warnings.push(LocalizedMessage::new("tolab-shared-pdf", [("path", format!("{path:?}"))]));
        return None;
    }
    Some(index)
}

impl Paper<'_> {
    fn artifact(&self, path: &Path) -> bool {
        let rel = path.strip_prefix(self.root).unwrap();
        !review::is_material(rel)
            && !has_parent(rel, |part| matches!(part, "reference" | "references" | "reading" | "review" | "reviews" | "review-frozen"))
            && (rel.parent() == Some(Path::new("")) || has_parent(rel, artifact_dir)
                || rel.parent().is_some_and(|parent| parent.ends_with("paper"))
                || self.roots.iter().any(|(tex, _)| tex.with_extension("pdf") == rel))
    }

    fn entry_pdf(&self, entry: &ManuscriptEntry) -> PathBuf {
        if self.roots.len() == 1 {
            Path::new("build").join(entry.tex_root.file_name().unwrap()).with_extension("pdf")
        } else {
            entry.pdf()
        }
    }

    fn match_pdf(&self, tex: &Path, pdf: &Path) -> u8 {
        let name = pdf_key(stem(pdf));
        let root = pdf_key(stem(tex));
        let title = pdf_key(&self.title);
        if pdf.strip_prefix(self.root).is_ok_and(|rel| tex.with_extension("pdf") == rel) {
            4
        } else if name == root {
            3
        } else if suffix(&name, &title).is_some_and(|ending| ending == format!("-{root}")) {
            2
        } else if name == title && (self.roots.len() == 1
            || (root == "main" && tex.parent() == Some(Path::new(""))))
        {
            1
        } else if root == "main" && suffix(&name, &title).is_some_and(|ending| {
            let Some(variant) = ending.strip_prefix('-') else { return false };
            !variant.is_empty() && has_parent(tex, |part| {
                pdf_key(part.strip_prefix("harness-").unwrap_or(part)) == variant
            })
        }) {
            1
        } else {
            0
        }
    }

    fn write(
        self, source: &OwnedFd, files: &[&Path], mut pdfs: Vec<&Path>, plan: &mut Plan,
    ) -> Result<()> {
        let mut outputs = Vec::new();
        let mut reserved: BTreeSet<_> = self.roots.iter().map(|(_, entry)| name_key(text(&self.entry_pdf(entry)))).collect();
        for (tex, entry) in &self.roots {
            let out = self.entry_pdf(entry);
            plan.entries.insert(self.deck.join(&entry.tex_root), self.deck.join(&out));
            // Only pair a PDF when this entry is its unique best match in the deck.
            let best = pdfs.iter().enumerate().filter_map(|(i, pdf)| {
                let rank = self.match_pdf(tex, pdf);
                (rank > 0 && self.roots.iter().filter(|(other, _)| other != tex)
                    .all(|(other, _)| self.match_pdf(other, pdf) < rank))
                    .then_some((rank, std::cmp::Reverse(i)))
            }).max();
            if let Some((_, std::cmp::Reverse(i))) = best {
                plan.copies.insert(self.deck.join(&out), pdfs.remove(i).to_owned());
                outputs.push(out);
            }
        }
        for pdf in pdfs {
            let filename = pdf.file_name().unwrap();
            let flat = Path::new("build").join(filename);
            let mut out = flat.clone();
            if !reserved.insert(name_key(text(&flat))) {
                // Preserve provenance and avoid overwriting the build for any entry.
                out = Path::new("build/legacy").join(pdf);
                if !reserved.insert(name_key(text(&out))) {
                    let hash = digest(text(pdf).as_bytes());
                    out = Path::new("build/legacy").join(&hash[..16]).join(filename);
                    reserved.insert(name_key(text(&out)));
                }
            }
            outputs.push(out.clone());
            plan.copies.insert(self.deck.join(out), pdf.to_owned());
        }
        for (path, out) in &self.sources {
            plan.copies.insert(self.deck.join(out), self.root.join(path));
        }
        for variant in &self.variants {
            let relative = Path::new("source").join(variant);
            let target = self.deck.join(&relative);
            let config = target.join("harness.toml");
            if !plan.copies.contains_key(&config) {
                let mut config = toml::Table::new();
                config.insert("kind".into(), "paper".into());
                config.insert("title".into(), format!("{} ({})", self.title, text(variant)).into());
                if self.sources.iter().any(|(path, _)| *path == variant.join("structure.yml")) {
                    config.insert("structure".into(), "structure.yml".into());
                }
                plan.generated.insert(target.join("harness.toml"), toml::to_string(&config)?);
            }
            plan.projects.push((self.root.join(variant), target));
        }
        let mut entries: Vec<_> = self.roots.into_iter().map(|(_, entry)| entry).collect();
        let build = match entries.len() {
            0 => None,
            1 => {
                let main = entries.pop().unwrap();
                Some(BuildConfig { auto: false, tex_root: Some(main.tex_root), engine: main.engine, entries })
            }
            _ => Some(BuildConfig { auto: false, tex_root: None, engine: None, entries }),
        };
        let metadata = review::collect(source, self.root, &self.deck, files, plan)?;
        let config = DeckConfig {
            kind: "paper",
            title: metadata.title.as_deref().unwrap_or(&self.title),
            dirs: self.dirs,
            structure: self.structure,
            outputs,
            build,
            metadata: &metadata,
        };
        // Standalone card harnesses already have their own product entry point.
        if self.outline || config.build.is_some() || !config.outputs.is_empty() || !config.dirs.is_empty()
            || config.structure.is_some() || metadata.has_originals
        {
            plan.generated.insert(self.deck.join("deck.toml"), toml::to_string(&config)?);
            plan.projects.push((self.project, self.deck));
        }
        Ok(())
    }
}

pub(super) fn papers(source: &OwnedFd, source_path: &Path, inventory: &Inventory, plan: &mut Plan) -> Result<()> {
    let files: Vec<_> = inventory.iter().filter(|(path, kind)| **kind == Kind::File
        && !["lean", "research", "website", "templates", "writing/_template"].iter().any(|root| path.starts_with(root)))
        .map(|(path, _)| path.as_path()).collect();
    let mut roots: Vec<_> = inventory.iter().filter(|(path, kind)| **kind == Kind::Directory
        && path.parent().is_some_and(|p| p == Path::new("writing") || p == Path::new("papers")))
        .map(|(path, _)| path.as_path()).collect();
    if roots.is_empty() {
        roots.push(Path::new(""));
    }
    let mut names = BTreeSet::new();
    let mut papers = Vec::new();
    for root in roots.into_iter().filter(|root| *root != Path::new("writing/_template")) {
        if let Some(paper) = choose_sources(source, source_path, &files, root, &mut names, plan)? {
            papers.push(paper);
        }
    }
    let mut pdfs = vec![Vec::new(); papers.len()];
    for pdf in files.iter().copied().filter(|path| extension(path, "pdf")) {
        let owner = if let Ok(relative) = pdf.strip_prefix("output") {
            if review::is_material(relative) {
                continue;
            }
            global_pdf_owner(pdf, &papers, plan)
        } else {
            papers.iter().position(|paper| pdf.starts_with(paper.root) && paper.artifact(pdf))
        };
        if let Some(index) = owner {
            pdfs[index].push(pdf);
        }
    }
    for (paper, pdfs) in papers.into_iter().zip(pdfs) {
        paper.write(source, &files, pdfs, plan)?;
    }
    Ok(())
}

pub(super) fn references(inventory: &Inventory, plan: &mut Plan) {
    let target = Path::new("references");
    let mut keys = BTreeSet::from([name_key("index.bib")]);
    if inventory.get(Path::new("index.bib")) == Some(&Kind::File) {
        plan.copies.insert(target.join("index.bib"), "index.bib".into());
    } else if inventory.get(Path::new("references/index.bib")) == Some(&Kind::File) {
        plan.copies.insert(target.join("index.bib"), "references/index.bib".into());
    }
    for scope in ["references", "reference", "reading"] {
        let scope = Path::new(scope);
        for (path, kind) in inventory.range(scope.to_owned()..).take_while(|(path, _)| path.starts_with(scope)) {
            if *kind != Kind::Directory || path.parent() != Some(scope) {
                continue;
            }
            let name = path.file_name().unwrap().to_str().unwrap();
            if name.starts_with('_') {
                continue;
            }
            let key = if scope == Path::new("reading") { format!("reading-{name}") } else { name.to_string() };
            let files: Vec<_> = inventory.range(path.clone()..).take_while(|(candidate, _)| candidate.starts_with(path))
                .filter(|(candidate, kind)| **kind == Kind::File && !candidate.strip_prefix(path).unwrap().components()
                    .any(|part| part.as_os_str().to_str().is_some_and(|part| part.starts_with('_') || artifact_dir(part))))
                .map(|(path, _)| path.as_path()).collect();
            if aliased_paths(&files).is_some() || !keys.insert(name_key(&key)) {
                plan.warnings.push(LocalizedMessage::new("tolab-reference-collision", [("path", format!("{path:?}"))]));
                continue;
            }
            for file in files {
                plan.copies.insert(target.join(&key).join(file.strip_prefix(path).unwrap()), file.to_owned());
            }
        }
        let mut flat: BTreeMap<&str, Vec<&Path>> = BTreeMap::new();
        for (path, kind) in inventory.range(scope.to_owned()..).take_while(|(path, _)| path.starts_with(scope)) {
            if *kind == Kind::File && path.parent() == Some(scope) {
                let name = path.file_name().unwrap().to_str().unwrap();
                let key = name.strip_suffix(".reference.md").unwrap_or_else(|| stem(path));
                if !key.starts_with('_') && !key.eq_ignore_ascii_case("index") {
                    flat.entry(key).or_default().push(path);
                }
            }
        }
        for (name, files) in flat {
            if !files.iter().any(|path| ["pdf", "txt", "tex"].iter().any(|ext| extension(path, ext))
                || (scope == Path::new("reading") && !stem(path).eq_ignore_ascii_case("readme") && extension(path, "md")))
            {
                continue;
            }
            let key = if scope == Path::new("reading") { format!("reading-{name}") } else { name.to_owned() };
            if !keys.insert(name_key(&key)) || aliased_paths(&files).is_some() {
                for path in files {
                    plan.warnings.push(LocalizedMessage::new("tolab-reference-collision", [("path", format!("{path:?}"))]));
                }
                continue;
            }
            for path in files {
                let file = path.file_name().unwrap().to_str().unwrap();
                let file = if file.ends_with(".reference.md") { "reference.md" } else { file };
                plan.copies.insert(target.join(&key).join(file), path.to_owned());
            }
        }
    }
}

pub(super) fn harnesses(source: &OwnedFd, plan: &mut Plan) -> Result<()> {
    let mut relocated: BTreeMap<_, _> = plan.projects.iter().map(|(old, new)| {
        (old.clone(), new.clone())
    }).collect();
    for (new, old) in &plan.copies {
        let (mut old, mut new) = (old.as_path(), new.as_path());
        while !old.as_os_str().is_empty() && !new.as_os_str().is_empty() {
            relocated.entry(old.to_owned()).or_insert_with(|| new.to_owned());
            (old, new) = (old.parent().unwrap(), new.parent().unwrap());
        }
    }
    let mut configs = plan.projects.clone();
    configs.extend(plan.copies.iter().filter_map(|(new, old)| {
        let parent = new.parent()?;
        (parent.starts_with("research") && parent.components().count() > 2
            && ["deck.toml", "cards.toml", "harness.toml"].iter().any(|name| new.ends_with(name)))
            .then(|| (old.parent().unwrap().to_owned(), parent.to_owned()))
    }));
    configs.sort();
    configs.dedup();
    for (old, new) in &configs {
        let is_research = new.starts_with("research") && new.components().count() == 2;
        let names: &[_] = if is_research || new.starts_with("research") {
            &["deck.toml", "cards.toml", "harness.toml"]
        } else {
            &["harness.toml"]
        };
        let Some((existing, original)) = names.iter().find_map(|name| {
            let path = new.join(name);
            plan.copies.get(&path).cloned().map(|original| (path, original))
        }) else { continue };
        let manifest = if is_research { new.join("deck.toml") } else { existing.clone() };
        let mut input = String::new();
        let read = regular_file(source, &original)?.take(MAX_TEX_SCAN + 1).read_to_string(&mut input);
        let original_config = read.ok().filter(|_| input.len() as u64 <= MAX_TEX_SCAN)
            .and_then(|_| toml::from_str::<toml::Table>(&input).ok());
        let mut warnings = Vec::new();
        let mut config = original_config.unwrap_or_else(|| {
            warnings.push(original.file_name().unwrap().to_str().unwrap());
            toml::Table::new()
        });

        if is_research {
            config.insert("kind".into(), "research".into());
            config.entry("title").or_insert_with(|| text(Path::new(old.file_name().unwrap())).into());
        } else if !new.starts_with("research") {
            config.entry("kind").or_insert_with(|| "paper".into());
        }
        let workspace_base = config.remove("path_base").and_then(|value| value.as_str().map(str::to_owned))
            .is_some_and(|base| base == "workspace");
        let path_value = |value: &toml::Value, workspace_relative| {
            let relative = value.as_str()?;
            if relative.is_empty() {
                return Some(value.clone());
            }
            let base = if workspace_relative { Path::new("") } else { old.as_path() };
            let path = local_path(base, Path::new(relative))?;
            let target = relocated.get(&path)?;
            // These are still relative to the migrated deck, even for formerly workspace-relative settings.
            let relative = fuzukue_cards::workspace_paths::relative(new, target).ok()?;
            Some(toml::Value::String(text(&relative).to_owned()))
        };
        for key in ["bibliography", "preamble", "macros", "structure", "cards_dir"] {
            if let Some(value) = config.get(key).filter(|value| value.is_str()) {
                if let Some(path) = path_value(value, false) {
                    config.insert(key.to_owned(), path);
                } else {
                    config.remove(key);
                    warnings.push(key);
                }
            }
        }
        for field in ["dirs", "papers", "outputs"] {
            let Some(paths) = config.get_mut(field).and_then(toml::Value::as_array_mut) else { continue };
            paths.retain_mut(|value| {
                if let Some(path) = path_value(value, false) {
                    *value = path;
                    true
                } else {
                    warnings.push(field);
                    false
                }
            });
        }
        for (key, workspace_relative) in [("external_harnesses", workspace_base), ("external", false)] {
            if let Some(table) = config.get_mut(key).and_then(toml::Value::as_table_mut) {
                let paths = std::mem::take(table);
                for (name, value) in paths {
                    if let Some(path) = path_value(&value, workspace_relative) {
                        table.insert(name, path);
                    } else {
                        warnings.push(key);
                    }
                }
            }
        }
        if config.contains_key("html_out") {
            config.insert("html_out".into(), "html".into());
        }
        if let Some(build) = config.get_mut("build").and_then(toml::Value::as_table_mut) {
            build.insert("auto".into(), false.into());
        }

        if let Some(project) = new.parent().and_then(Path::parent).filter(|_| new.starts_with("papers")) {
            let title = old.parent().and_then(Path::file_name).and_then(OsStr::to_str).unwrap_or("");
            let variant = old.file_name().and_then(OsStr::to_str).unwrap_or("");
            let outputs: Vec<_> = plan.copies.iter().filter_map(|(pdf, original)| {
                if !extension(pdf, "pdf") || !pdf.starts_with(project.join("build")) {
                    return None;
                }
                let name = pdf_key(stem(original));
                let variant_pdf = if let Some(language) = variant.strip_prefix("harness-").map(pdf_key) {
                    suffix(&name, &pdf_key(title)).is_some_and(|ending| {
                        ending.trim_start_matches('-').split(['-', '.']).any(|part| part == language)
                    })
                } else {
                    suffix(&name, &pdf_key(title)).is_some_and(|ending| matches!(ending, "-cards" | "-full"))
                };
                (original.starts_with(old) || variant_pdf)
                    .then(|| fuzukue_cards::workspace_paths::relative(new, pdf).ok()).flatten()
            }).collect();
            if !outputs.is_empty() {
                config.insert("outputs".into(), toml::Value::try_from(outputs)?);
            }
        }

        warnings.sort_unstable();
        warnings.dedup();
        for field in warnings {
            plan.warnings.push(LocalizedMessage::new("tolab-harness-path", [
                ("path", format!("{original:?}")), ("field", field.to_owned())
            ]));
        }
        // Keep original metadata and comments separately from the relocated manifest.
        let stem = stem(&existing);
        let archive = (0..).map(|i| {
            let name = if i == 0 { format!("legacy-{stem}.toml") } else { format!("legacy-{stem}-{i}.toml") };
            new.join(name)
        }).find(|path| {
            !plan.copies.contains_key(path) && !plan.generated.contains_key(path)
        }).unwrap();
        plan.copies.remove(&existing);
        plan.copies.insert(archive, original);
        plan.generated.insert(manifest, toml::to_string(&config)?);
    }
    Ok(())
}
