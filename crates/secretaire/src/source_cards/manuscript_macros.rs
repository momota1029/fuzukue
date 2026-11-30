use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use fuzukue_cards::latex_book::{document_dependencies, macro_events, MacroEvent};
use fuzukue_proto::MathMacro;

pub(super) const WIRE_BUDGET: usize = 128 * 1024;
const SOURCE_BUDGET: usize = 32 * 1024 * 1024;
const MAX_VISITS: usize = 2048;
const MAX_DEPTH: usize = 64;

pub(super) fn collect(root: &Path, repository: &Path, watch: impl FnMut(&Path)) -> Arc<[MathMacro]> {
    let mut loader = Loader {
        base: root.parent().unwrap(),
        repository,
        watch,
        active: HashSet::new(),
        packages: HashSet::new(),
        texts: HashMap::new(),
        definitions: BTreeMap::new(),
        remaining: SOURCE_BUDGET,
        visits: MAX_VISITS,
    };
    loader.visit(root);
    // A snapshot can carry the definitions together with a bounded page.
    let mut remaining = WIRE_BUDGET - 2;
    loader.definitions.into_values().flatten().filter(|definition| {
        let Some(size) = crate::bounded_json_len(definition, remaining.saturating_sub(1)) else {
            return false;
        };
        remaining -= size + 1;
        true
    }).collect()
}

struct Loader<'a, F> {
    base: &'a Path,
    repository: &'a Path,
    watch: F,
    active: HashSet<PathBuf>,
    packages: HashSet<PathBuf>,
    texts: HashMap<PathBuf, Option<Arc<str>>>,
    definitions: BTreeMap<String, Option<MathMacro>>,
    remaining: usize,
    visits: usize,
}

impl<F: FnMut(&Path)> Loader<'_, F> {
    fn visit(&mut self, path: &Path) {
        if self.visits == 0 || self.active.len() == MAX_DEPTH || self.active.contains(path) {
            return;
        }
        self.visits -= 1;
        let text = self.texts.entry(path.to_owned()).or_insert_with(|| {
            let file = File::open(path).ok()?;
            let mut bytes = Vec::new();
            file.take(self.remaining as u64 + 1).read_to_end(&mut bytes).ok()?;
            (bytes.len() <= self.remaining).then_some(())?;
            String::from_utf8(bytes).ok().map(Arc::<str>::from)
        }).clone();
        let Some(text) = text else { return };
        let Some(remaining) = self.remaining.checked_sub(text.len()) else { return };
        self.remaining = remaining;
        for (name, extension) in document_dependencies(&text).inputs {
            if extension == "bib" {
                self.resolve(path, &name, extension);
            }
        }
        self.active.insert(path.to_owned());
        for event in macro_events(&text) {
            match event {
                MacroEvent::Definition { name, definition, provide, .. } => {
                    if !provide || !self.definitions.contains_key(name) {
                        self.definitions.insert(name.into(), definition);
                    }
                }
                MacroEvent::Dependency { name, extension, .. } => {
                    let Some(input) = self.resolve(path, name, extension) else { continue };
                    if extension == "tex" || self.packages.insert(input.clone()) {
                        self.visit(&input);
                    }
                }
            }
        }
        self.active.remove(path);
    }

    fn resolve(&mut self, source: &Path, name: &str, extension: &str) -> Option<PathBuf> {
        let name = Path::new(name);
        if !name.is_relative() || super::protected_path(name) {
            return None;
        }
        let mut name = name.to_owned();
        if extension != "tex" && name.extension().is_none_or(|suffix| suffix != extension) {
            name.as_mut_os_string().push(format!(".{extension}"));
        } else if name.extension().is_none() {
            name.set_extension(extension);
        }
        let repository = (extension != "tex").then_some(self.repository);
        for directory in [self.base, source.parent()?].into_iter().chain(repository) {
            let requested = directory.join(&name);
            let Some(candidate) = super::dependency_candidate(self.repository, &requested) else { continue };
            (self.watch)(&candidate);
            let Ok(path) = requested.canonicalize() else { continue };
            if in_repository(self.repository, &path) && fs::metadata(&path).is_ok_and(|info| info.is_file()) {
                if path != candidate {
                    (self.watch)(&path);
                }
                return Some(path);
            }
        }
        None
    }
}

fn in_repository(repository: &Path, path: &Path) -> bool {
    path.strip_prefix(repository).is_ok_and(|relative| !super::protected_path(relative))
}
