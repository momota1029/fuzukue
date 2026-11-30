use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::Read,
    ops::Range,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use fuzukue_cards::latex_book::{macro_events, MacroEvent};
use fuzukue_proto::MathMacro;

pub(super) const WIRE_BUDGET: usize = 128 * 1024;
const SOURCE_BUDGET: usize = 32 * 1024 * 1024;
const MAX_VISITS: usize = 2048;
const MAX_DEPTH: usize = 64;

pub(super) struct ManuscriptMacros {
    pub(super) definitions: Arc<[MathMacro]>,
    pub(super) outside_inputs: HashSet<(PathBuf, Range<usize>)>,
}

pub(super) fn collect(root: &Path, repository: &Path, watch: impl FnMut(&Path)) -> ManuscriptMacros {
    let mut loader = Loader {
        base: root.parent().unwrap(),
        repository,
        watch,
        active: HashSet::new(),
        packages: HashSet::new(),
        texts: HashMap::new(),
        definitions: BTreeMap::new(),
        outside_inputs: HashSet::new(),
        remaining: SOURCE_BUDGET,
        visits: MAX_VISITS,
    };
    loader.visit(root);
    // A snapshot can carry the definitions together with a bounded page.
    let mut remaining = WIRE_BUDGET - 2;
    let definitions = loader.definitions.into_values().flatten().filter(|definition| {
        let Some(size) = crate::bounded_json_len(definition, remaining.saturating_sub(1)) else {
            return false;
        };
        remaining -= size + 1;
        true
    }).collect();
    ManuscriptMacros { definitions, outside_inputs: loader.outside_inputs }
}

struct Loader<'a, F> {
    base: &'a Path,
    repository: &'a Path,
    watch: F,
    active: HashSet<PathBuf>,
    packages: HashSet<PathBuf>,
    texts: HashMap<PathBuf, Option<Arc<str>>>,
    definitions: BTreeMap<String, Option<MathMacro>>,
    outside_inputs: HashSet<(PathBuf, Range<usize>)>,
    remaining: usize,
    visits: usize,
}

struct Contents {
    has_definitions: bool,
    macro_only: bool,
}

impl<F: FnMut(&Path)> Loader<'_, F> {
    // None means unreadable or outside the scan budget.
    fn visit(&mut self, path: &Path) -> Option<Contents> {
        if self.visits == 0 || self.active.len() == MAX_DEPTH || self.active.contains(path) {
            return None;
        }
        self.visits -= 1;
        let text = self.texts.entry(path.to_owned()).or_insert_with(|| {
            let file = File::open(path).ok()?;
            let mut bytes = Vec::new();
            file.take(self.remaining as u64 + 1).read_to_end(&mut bytes).ok()?;
            (bytes.len() <= self.remaining).then_some(())?;
            String::from_utf8(bytes).ok().map(Arc::<str>::from)
        }).clone()?;
        self.remaining = self.remaining.checked_sub(text.len())?;
        self.active.insert(path.to_owned());
        let mut has_definitions = false;
        let mut macro_only = true;
        let mut covered = 0;
        for event in macro_events(&text) {
            let (start, end) = match &event {
                MacroEvent::Definition { range, .. } => (range.start, range.end),
                MacroEvent::Dependency { command, end, .. } => (command.start, *end),
            };
            if start >= covered {
                macro_only &= setup_only(&text[covered..start]);
            }
            covered = covered.max(end);
            match event {
                MacroEvent::Definition { name, definition, provide, .. } => {
                    has_definitions = true;
                    if !provide || !self.definitions.contains_key(name) {
                        self.definitions.insert(name.into(), definition);
                    }
                }
                MacroEvent::Dependency { command, name, extension, .. } => {
                    let Some(input) = self.resolve(path, name, extension) else {
                        macro_only &= extension == "sty";
                        continue;
                    };
                    if extension == "sty" && !self.packages.insert(input.clone()) {
                        continue;
                    }
                    let child = self.visit(&input);
                    has_definitions |= child.as_ref().is_some_and(|child| child.has_definitions);
                    if extension == "tex" {
                        let child_is_setup = child.as_ref().is_some_and(|child| child.macro_only);
                        macro_only &= child_is_setup;
                        if child_is_setup && !input.starts_with(self.base)
                            && child.is_some_and(|child| child.has_definitions)
                        {
                            self.outside_inputs.insert((path.to_owned(), command));
                        }
                    }
                }
            }
        }
        macro_only &= setup_only(&text[covered..]);
        self.active.remove(path);
        Some(Contents { has_definitions, macro_only })
    }

    fn resolve(&mut self, source: &Path, name: &str, extension: &str) -> Option<PathBuf> {
        let name = Path::new(name);
        if !name.is_relative() || protected(name) {
            return None;
        }
        let mut name = name.to_owned();
        if extension == "sty" && name.extension().is_none_or(|suffix| suffix != "sty") {
            name.as_mut_os_string().push(".sty");
        } else if name.extension().is_none() {
            name.set_extension(extension);
        }
        let repository = (extension == "sty").then_some(self.repository);
        for directory in [self.base, source.parent()?].into_iter().chain(repository) {
            let requested = directory.join(&name);
            let Some(parent) = requested.parent().and_then(|path| path.canonicalize().ok()) else { continue };
            let candidate = parent.join(requested.file_name()?);
            if !in_repository(self.repository, &candidate) {
                continue;
            }
            (self.watch)(&candidate);
            let Ok(path) = candidate.canonicalize() else { continue };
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

// Any unmatched content may belong to a manuscript unit that Tojihimo could not read.
fn setup_only(mut text: &str) -> bool {
    loop {
        text = text.trim_start();
        if text.is_empty() {
            return true;
        }
        if text.starts_with('%') {
            text = text.split_once('\n').map_or("", |(_, rest)| rest);
            continue;
        }
        let Some(command) = text.strip_prefix('\\') else { return false };
        let end = command.bytes().take_while(|byte| byte.is_ascii_alphabetic()).count();
        match &command[..end] {
            "endinput" => return true,
            "relax" | "makeatletter" | "makeatother" | "ExplSyntaxOn" | "ExplSyntaxOff" => {
                text = &command[end..];
            }
            _ => return false,
        }
    }
}

fn in_repository(repository: &Path, path: &Path) -> bool {
    path.strip_prefix(repository).is_ok_and(|relative| !protected(relative))
}

fn protected(path: &Path) -> bool {
    path.components().any(|part| {
        matches!(part, Component::Normal(name) if [".git", "threads", ".fuzukue", ".tojihimo", ".local"].iter().any(|part| name == *part))
    }) || fuzukue_proto::is_thread_save_artifact(path)
}
