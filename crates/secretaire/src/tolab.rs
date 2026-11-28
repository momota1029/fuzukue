use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use fuzukue_i18n::Locale;
use fuzukue_proto::LocalizedMessage;
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
use rustix::io::Errno;
use serde::Serialize;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::confined_fs::{open_beneath, open_root, DIR_FLAGS};
use crate::workspace_layout;

const MANIFEST: &str = "tolab-manifest.json";
const MAX_ENTRIES: usize = 4096;
const MAX_DEPTH: usize = 32;
const MAX_FILE: u64 = 128 * 1024 * 1024;
const MAX_TOTAL: u64 = 512 * 1024 * 1024;
const PRIVATE_DIR: Mode = Mode::RUSR.union(Mode::WUSR).union(Mode::XUSR);
const PRIVATE_FILE: Mode = Mode::RUSR.union(Mode::WUSR);
const EQUIVALENTS: [(&str, &str); 2] = [
    ("book-harness", include_str!("../../../skills/lab-layout/book-harness.md")),
    ("reading-proof-review", include_str!("../../../skills/lab-layout/reading-proof-review.md")),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Directory,
    Skipped,
}

type Inventory = BTreeMap<PathBuf, Kind>;

fn text(path: &Path) -> &str {
    path.to_str().expect("inventory and arguments use UTF-8 paths")
}

fn nfc(s: &str) -> String {
    s.nfc().collect()
}

fn name_key(s: &str) -> String {
    // Reserve case and canonical equivalents even on a case-sensitive volume.
    s.nfc().flat_map(char::to_uppercase).flat_map(char::to_lowercase).nfc().collect()
}

fn saved_data(name: &str) -> bool {
    matches!(
        name_key(name).as_str(),
        ".fuzukue" | "threads" | "inbox" | "memos" | "diary"
    )
}

fn excluded(name: &str) -> bool {
    name.starts_with('.') || saved_data(name) || name_key(name) == "node_modules"
}

fn components(path: &Path) -> impl Iterator<Item = &OsStr> {
    path.components().filter_map(|part| match part {
        Component::Normal(name) => Some(name),
        _ => None,
    })
}

fn argument_path(path: OsString) -> Result<PathBuf> {
    let path = std::path::absolute(path)?;
    let value = path.to_str().context(crate::l10n::cli_text("tolab-path-utf8"))?;
    ensure!(!value.chars().any(char::is_control), crate::l10n::cli_text("tolab-path-control"));
    ensure!(!path.components().any(|c| c == Component::ParentDir), crate::l10n::cli_text("tolab-path-parent"));
    let mut previous = "";
    for name in components(&path).filter_map(OsStr::to_str) {
        ensure!(
            !saved_data(name) && !(previous == ".local" && name_key(name) == "state"),
            crate::l10n::cli_text("tolab-path-records")
        );
        previous = name;
    }
    Ok(path)
}

fn children(dir: &OwnedFd) -> Result<Vec<(String, FileType)>> {
    let mut names = Vec::new();
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let raw = entry.file_name();
        if matches!(raw.to_bytes(), b"." | b"..") {
            continue;
        }
        ensure!(names.len() < MAX_ENTRIES, crate::l10n::cli_text("tolab-directory-limit"));
        let name = raw.to_str().context(crate::l10n::cli_text("tolab-filename-utf8"))?;
        let info = fs::statat(dir, raw, AtFlags::SYMLINK_NOFOLLOW)?;
        names.push((name.to_owned(), FileType::from_raw_mode(info.st_mode)));
    }
    names.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(names)
}

fn scan(dir: &OwnedFd, prefix: &Path, depth: usize, inventory: &mut Inventory, source: bool) -> Result<()> {
    for (name, file_type) in children(dir)? {
        let max_entries = if source { MAX_ENTRIES } else { MAX_ENTRIES * 4 };
        let max_depth = if source { MAX_DEPTH } else { MAX_DEPTH + 3 };
        ensure!(inventory.len() < max_entries, crate::l10n::cli_format("tolab-entry-limit", &[("max_entries", max_entries.to_string())]));
        ensure!(depth <= max_depth, crate::l10n::cli_format("tolab-depth-limit", &[("max_depth", max_depth.to_string())]));
        let path = prefix.join(&name);
        // A repeated apply checks the one generated marker without scanning app records.
        let skipped = if source {
            excluded(&name)
        } else if prefix == Path::new(workspace_layout::PRIVATE) {
            path != Path::new(workspace_layout::VERSION) || file_type != FileType::RegularFile
        } else {
            saved_data(&name) && path != Path::new(workspace_layout::PRIVATE)
        };
        let kind = if skipped {
            Kind::Skipped
        } else {
            match file_type {
                FileType::Directory => Kind::Directory,
                FileType::RegularFile => Kind::File,
                _ => Kind::Skipped,
            }
        };
        inventory.insert(path.clone(), kind);
        if kind == Kind::Directory {
            let child = open_beneath(dir, Path::new(&name), DIR_FLAGS, true)?;
            scan(&child, &path, depth + 1, inventory, source)?;
        }
    }
    Ok(())
}

fn regular_file(root: &OwnedFd, path: &Path) -> Result<File> {
    // NONBLOCK also prevents a raced-in FIFO from blocking before fstat.
    let fd = open_beneath(root, path, OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK, true)
        .with_context(|| crate::l10n::cli_format("tolab-open-file", &[("path", format!("{path:?}"))]))?;
    let file = File::from(fd);
    let info = file.metadata()?;
    ensure!(info.is_file() && info.len() <= MAX_FILE, crate::l10n::cli_format("tolab-file-limit", &[("path", format!("{path:?}"))]));
    Ok(file)
}

fn hash_file(root: &OwnedFd, path: &Path, budget: &mut u64, output: Option<File>) -> Result<String> {
    let mut input = regular_file(root, path)?;
    let mut remaining = (*budget).min(MAX_FILE);
    let mut hasher = Sha256::new();
    let mut output = output;
    let mut chunk = [0; 64 * 1024];
    loop {
        let n = input.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        ensure!(n as u64 <= remaining, crate::l10n::cli_format("tolab-byte-limit", &[("path", format!("{path:?}"))]));
        remaining -= n as u64;
        *budget -= n as u64;
        hasher.update(&chunk[..n]);
        if let Some(file) = output.as_mut() {
            file.write_all(&chunk[..n])?;
        }
    }
    if let Some(file) = output {
        file.sync_all()?;
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn skills(source: &OwnedFd) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    for path in ["skills", ".agents/skills", ".claude/skills"] {
        let root = match open_beneath(source, Path::new(path), DIR_FLAGS, true) {
            Ok(root) => root,
            Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => continue,
            Err(error) => return Err(error.into()),
        };
        for (name, kind) in children(&root)? {
            if kind != FileType::Directory || excluded(&name) {
                continue;
            }
            let dir = open_beneath(&root, Path::new(&name), DIR_FLAGS, true)?;
            if fs::statat(&dir, "SKILL.md", AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile)
            {
                found.insert(name);
            }
        }
    }
    Ok(found)
}

fn extension(path: &Path, suffix: &str) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|ext| ext.eq_ignore_ascii_case(suffix))
}

fn stem(path: &Path) -> &str {
    path.file_stem().and_then(OsStr::to_str).unwrap()
}

fn manuscript_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(OsStr::to_str) else { return false };
    !excluded(name) && !components(path.parent().unwrap()).any(|part| {
        let part = part.to_str().unwrap();
        excluded(part) || matches!(name_key(part).as_str(),
            "build" | "output" | "cards" | "references" | "reference" | "skills")
    }) && ["tex", "bib", "sty", "cls", "bst", "png", "jpg", "jpeg", "eps", "svg"]
        .iter().any(|ext| extension(path, ext))
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn deck_name(title: &str, original: &Path, used: &mut BTreeSet<String>) -> (String, Option<&'static str>) {
    let portable = crate::workspace::portable_deck_name(title);
    if portable && used.insert(name_key(title)) {
        return (title.to_owned(), None);
    }
    let hash = digest(format!("{}\0{title}", nfc(text(original))).as_bytes());
    let (base, reason) = if portable {
        let prefix = &title[..title.floor_char_boundary(230)];
        (format!("{prefix}-{}", &hash[..16]), "tolab-deck-name-collision")
    } else {
        (format!("paper-{}", &hash[..16]), "tolab-deck-name-reserved")
    };
    let name = (0..).map(|i| if i == 0 { base.clone() } else { format!("{base}-{i}") })
        .find(|name| used.insert(name_key(name))).unwrap();
    (name, Some(reason))
}

fn aliased_paths(paths: &[&Path]) -> Option<(PathBuf, PathBuf)> {
    let mut seen = BTreeMap::new();
    for path in paths {
        for part in path.ancestors().take_while(|p| !p.as_os_str().is_empty()) {
            let key = name_key(text(part));
            if let Some(previous) = seen.insert(key, part) {
                if previous != part {
                    return Some((previous.to_owned(), part.to_owned()));
                }
            }
        }
    }
    None
}

#[derive(Default)]
struct Plan {
    projects: Vec<(PathBuf, PathBuf)>,
    copies: BTreeMap<PathBuf, PathBuf>, // destination -> source
    generated: BTreeMap<PathBuf, String>,
    warnings: Vec<LocalizedMessage>,
    unmapped: Vec<PathBuf>,
    skills: BTreeSet<String>,
}

#[derive(Serialize)]
struct DeckConfig<'a> {
    kind: &'static str,
    title: &'a str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    outputs: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    build: Option<BuildConfig>,
}

#[derive(Serialize)]
struct BuildConfig {
    auto: bool,
    tex_root: PathBuf,
}

fn plan(source: &OwnedFd, source_path: &Path) -> Result<Plan> {
    let mut inventory = Inventory::new();
    scan(source, Path::new(""), 1, &mut inventory, true)?;
    let mut plan = Plan::default();
    let files: Vec<_> = inventory.iter().filter(|(_, kind)| **kind == Kind::File)
        .map(|(path, _)| path.as_path()).collect();
    let mut roots: Vec<_> = inventory.iter()
        .filter(|(path, kind)| **kind == Kind::Directory
            && path.parent().is_some_and(|p| p == Path::new("writing") || p == Path::new("papers"))
            && !saved_data(path.file_name().unwrap().to_str().unwrap()))
        .map(|(path, _)| path.as_path()).collect();
    if roots.is_empty() {
        roots.push(Path::new(""));
    }
    let mut names = BTreeSet::new();
    let mut copied = BTreeSet::new();
    for root in roots {
        let title = nfc(root.file_name().or_else(|| source_path.file_name())
            .and_then(OsStr::to_str).context(crate::l10n::cli_text("tolab-source-name"))?);
        let top: Vec<_> = files.iter().copied()
            .filter(|path| path.parent() == Some(root)).collect();
        let tex: Vec<_> = top.iter().copied().filter(|path| path.extension() == Some(OsStr::new("tex"))).collect();
        let pdf: Vec<_> = top.iter().copied().filter(|path| extension(path, "pdf")).collect();
        let project = if root.as_os_str().is_empty() { Path::new(".") } else { root };
        let main = match (tex.as_slice(), pdf.as_slice()) {
            ([main], _) => Some(*main),
            ([], [_]) => None,
            _ => {
                plan.warnings.push(LocalizedMessage::new("tolab-ambiguous-manuscript", [("project", format!("{project:?}"))]));
                continue;
            }
        };
        let stem_name = stem(main.unwrap_or_else(|| pdf[0]));
        let deps: Vec<_> = files.iter().copied().filter_map(|path| {
            let rel = path.strip_prefix(root).ok()?;
            manuscript_file(rel).then_some(rel)
        }).collect();
        if let Some((a, b)) = aliased_paths(&deps) {
            plan.warnings.push(LocalizedMessage::new("tolab-aliased-manuscript", [("project", format!("{project:?}")), ("a", format!("{a:?}")), ("b", format!("{b:?}"))]));
            continue;
        }
        let (name, reason) = deck_name(&title, project, &mut names);
        let deck = Path::new("papers").join(name);
        if let Some(reason) = reason {
            plan.warnings.push(LocalizedMessage::new(reason, [
                ("project", format!("{project:?}")),
                ("deck", format!("{deck:?}")),
                ("title", format!("{title:?}")),
            ]));
        }
        let build_name = main.map(|path| {
            let filename = path.file_name().unwrap().to_str().unwrap();
            if crate::build::latexmk_accepts_root_name(filename) {
                return filename.to_owned();
            }
            let hash = digest(nfc(text(path)).as_bytes());
            let mut occupied: BTreeSet<_> = deps.iter().map(|p| name_key(text(p))).collect();
            let base = format!("tolab-root-{}", &hash[..16]);
            let name = (0..).map(|i| if i == 0 { format!("{base}.tex") } else { format!("{base}-{i}.tex") })
                .find(|name| occupied.insert(name_key(name))).unwrap();
            plan.warnings.push(LocalizedMessage::new("tolab-aliased-tex-root", [("path", format!("{path:?}")), ("name", format!("{name:?}"))]));
            name
        });
        let output_stem = build_name.as_ref().map_or(stem_name, |name| stem(Path::new(name)));
        let root_build = root.join("build");
        let mut candidates = files.iter().copied().filter(|path| {
            if !extension(path, "pdf") {
                return false;
            }
            let parent = path.parent();
            let same_stem = nfc(stem(path)) == nfc(stem_name);
            (same_stem && (parent == Some(root) || parent == Some(root_build.as_path())))
                || (parent == Some(Path::new("output")) && (same_stem || nfc(stem(path)) == title))
        });
        let pdf = match (candidates.next(), candidates.next()) {
            (Some(_), Some(_)) => {
                plan.warnings.push(LocalizedMessage::new("tolab-ambiguous-pdf", [("project", format!("{project:?}"))]));
                None
            }
            (Some(path), None) if copied.contains(path) => {
                plan.warnings.push(LocalizedMessage::new("tolab-shared-pdf", [("path", format!("{path:?}"))]));
                None
            }
            (path, _) => path,
        };
        let mut outputs = Vec::new();
        if let Some(path) = pdf {
            let output = Path::new("build").join(format!("{output_stem}.pdf"));
            plan.copies.insert(deck.join(&output), path.to_owned());
            copied.insert(path.to_owned());
            outputs.push(output);
        }
        let build = build_name.map(|name| BuildConfig {
            auto: false,
            tex_root: Path::new("source").join(name),
        });
        for rel in deps {
            let path = root.join(rel);
            let target = if Some(path.as_path()) == main {
                deck.join(&build.as_ref().unwrap().tex_root)
            } else {
                deck.join("source").join(rel)
            };
            copied.insert(path.clone());
            plan.copies.insert(target, path);
        }
        let config = DeckConfig { kind: "paper", title: &title, outputs, build };
        plan.generated.insert(deck.join("deck.toml"), toml::to_string(&config)?);
        plan.projects.push((project.to_owned(), deck));
    }

    plan.skills = skills(source)?;
    let mut config = "title = \"lab\"\n".to_owned();
    for (name, skill) in EQUIVALENTS {
        if plan.skills.contains(name) {
            plan.generated.insert(Path::new("rule-packs/lab-equivalents/skills").join(name).join("SKILL.md"), skill.into());
            plan.warnings.push(LocalizedMessage::new("tolab-mapped-skill", [("name", name.to_string())]));
        }
    }
    if EQUIVALENTS.iter().any(|(name, _)| plan.skills.contains(*name)) {
        config.push_str("\n[[rules]]\nsource = \"rule-packs/lab-equivalents\"\n");
    }
    for name in &plan.skills {
        if !EQUIVALENTS.iter().any(|(equivalent, _)| equivalent == name) {
            plan.warnings.push(LocalizedMessage::new("tolab-unmapped-skill", [("name", format!("{name:?}"))]));
        }
    }
    plan.generated.insert("fuzukue.toml".into(), config);
    plan.generated.insert(".gitignore".into(), workspace_layout::IGNORE_RULES.into());
    plan.generated.insert(workspace_layout::VERSION.into(), workspace_layout::VERSION_CONTENT.into());
    plan.unmapped = inventory.into_iter().filter(|(path, kind)| *kind != Kind::Directory && !copied.contains(path))
        .map(|(path, _)| path).collect();
    Ok(plan)
}

#[derive(Serialize)]
struct Entry<'a> {
    path: &'a Path,
    source: Option<&'a Path>,
    sha256: String,
}

#[derive(Serialize)]
struct Manifest<'a> {
    version: u32,
    source: &'a Path,
    destination: &'a Path,
    files: Vec<Entry<'a>>,
    unmapped: &'a [PathBuf],
    skills: &'a BTreeSet<String>,
    projects: &'a [(PathBuf, PathBuf)],
    warnings: &'a [LocalizedMessage],
}

impl Plan {
    fn manifest<'a>(&'a self, source: &OwnedFd, source_path: &'a Path, dest: &'a Path) -> Result<Manifest<'a>> {
        let mut budget = MAX_TOTAL;
        let mut files = Vec::with_capacity(self.copies.len() + self.generated.len());
        for (path, original) in &self.copies {
            files.push(Entry { path, source: Some(original), sha256: hash_file(source, original, &mut budget, None)? });
        }
        for (path, data) in &self.generated {
            files.push(Entry { path, source: None, sha256: digest(data.as_bytes()) });
        }
        Ok(Manifest {
            version: 1,
            source: source_path,
            destination: dest,
            files,
            unmapped: &self.unmapped,
            skills: &self.skills,
            projects: &self.projects,
            warnings: &self.warnings,
        })
    }
}

type Identity = (u64, u64);

fn identity(dir: &OwnedFd) -> Result<Identity> {
    let info = fs::fstat(dir)?;
    Ok((info.st_dev as u64, info.st_ino as u64))
}

fn source_root(path: &Path) -> Result<(OwnedFd, BTreeSet<Identity>)> {
    let mut dir = open_root(Path::new("/"))?;
    let mut chain = BTreeSet::from([identity(&dir)?]);
    for part in components(path) {
        dir = open_beneath(&dir, Path::new(part), DIR_FLAGS, false)
            .with_context(|| crate::l10n::cli_format("tolab-open-source", &[("path", format!("{path:?}"))]))?;
        chain.insert(identity(&dir)?);
    }
    Ok((dir, chain))
}

struct Destination<'a> {
    ancestor: OwnedFd,
    missing: Vec<&'a OsStr>,
    name: &'a OsStr,
    existing: Option<OwnedFd>,
}

fn destination<'a>(source: &OwnedFd, chain: &BTreeSet<Identity>, path: &'a Path) -> Result<Destination<'a>> {
    let name = path.file_name().context(crate::l10n::cli_text("tolab-destination-name"))?;
    let parent = path.parent().unwrap();
    let source_id = identity(source)?;
    let mut ancestor = open_root(Path::new("/"))?;
    ensure!(identity(&ancestor)? != source_id, crate::l10n::cli_text("tolab-same-directory"));
    let mut parts = components(parent);
    let mut missing = Vec::new();
    for part in parts.by_ref() {
        match open_beneath(&ancestor, Path::new(part), DIR_FLAGS, false) {
            Ok(dir) => {
                ensure!(identity(&dir)? != source_id, crate::l10n::cli_text("tolab-inside-source"));
                ancestor = dir;
            }
            Err(Errno::NOENT) => {
                missing.push(part);
                missing.extend(parts);
                break;
            }
            Err(error) => return Err(error).with_context(|| crate::l10n::cli_format("tolab-open-destination-ancestor", &[("part", format!("{part:?}"))])),
        }
    }
    let existing = if missing.is_empty() {
        match open_beneath(&ancestor, Path::new(name), DIR_FLAGS, false) {
            Ok(dir) => {
                ensure!(!chain.contains(&identity(&dir)?), crate::l10n::cli_text("tolab-contains-source"));
                Some(dir)
            }
            Err(Errno::NOENT) => None,
            Err(error) => return Err(error).context(crate::l10n::cli_text("tolab-destination-directory")),
        }
    } else {
        None
    };
    Ok(Destination { ancestor, missing, name, existing })
}

fn manifest_matches(root: &OwnedFd, expected: &[u8], files: &[Entry<'_>]) -> Result<()> {
    let mut actual = Vec::new();
    regular_file(root, Path::new(MANIFEST)).context(crate::l10n::cli_text("tolab-no-manifest"))?
        .take(expected.len() as u64 + 1).read_to_end(&mut actual)?;
    ensure!(actual == expected, crate::l10n::cli_text("tolab-different-manifest"));

    let mut inventory = Inventory::new();
    scan(root, Path::new(""), 1, &mut inventory, false)?;
    let mut paths = BTreeMap::new();
    paths.insert(MANIFEST.to_owned(), Kind::File);
    let mut budget = MAX_TOTAL + 64 * 1024;
    for entry in files {
        let path = entry.path;
        paths.insert(nfc(text(entry.path)), Kind::File);
        for parent in entry.path.ancestors().skip(1).take_while(|p| !p.as_os_str().is_empty()) {
            paths.insert(nfc(text(parent)), Kind::Directory);
        }
        ensure!(
            hash_file(root, entry.path, &mut budget, None)? == entry.sha256,
            crate::l10n::cli_format("tolab-edited", &[("path", format!("{path:?}"))])
        );
    }
    ensure!(
        inventory.len() == paths.len() && inventory.iter().all(|(path, kind)| paths.get(&nfc(text(path))) == Some(kind)),
        crate::l10n::cli_text("tolab-entries-changed")
    );
    Ok(())
}

fn make_dir(parent: &OwnedFd, name: &OsStr) -> Result<OwnedFd> {
    match fs::mkdirat(parent, name, PRIVATE_DIR) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(open_beneath(parent, Path::new(name), DIR_FLAGS, false)?)
}

fn create_file(root: &OwnedFd, path: &Path, dirs: &mut BTreeSet<PathBuf>) -> Result<File> {
    let mut parent = open_beneath(root, Path::new("."), DIR_FLAGS, true)?;
    let mut relative = PathBuf::new();
    for part in components(path.parent().unwrap()) {
        relative.push(part);
        if dirs.insert(relative.clone()) {
            fs::mkdirat(&parent, part, PRIVATE_DIR)
                .with_context(|| crate::l10n::cli_format("tolab-create-directory", &[("relative", format!("{relative:?}"))]))?;
        }
        parent = open_beneath(&parent, Path::new(part), DIR_FLAGS, true)?;
    }
    let fd = fs::openat(
        &parent,
        path.file_name().unwrap(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        PRIVATE_FILE,
    ).with_context(|| crate::l10n::cli_format("tolab-create-file", &[("path", format!("{path:?}"))]))?;
    Ok(File::from(fd))
}

fn clear_stage(dir: &OwnedFd) -> Result<()> {
    for (name, kind) in children(dir)? {
        let flags = if kind == FileType::Directory {
            let child = open_beneath(dir, Path::new(&name), DIR_FLAGS, true)?;
            clear_stage(&child)?;
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        };
        fs::unlinkat(dir, name, flags)?;
    }
    Ok(())
}

fn write_workspace(source: &OwnedFd, target: Destination<'_>, plan: &Plan, files: &[Entry<'_>], manifest: &[u8]) -> Result<()> {
    let mut parent = target.ancestor;
    for part in target.missing {
        parent = make_dir(&parent, part)?;
        ensure!(identity(&parent)? != identity(source)?, crate::l10n::cli_text("tolab-inside-source"));
    }
    let name = format!(".tolab-{:032x}", rand::random::<u128>());
    fs::mkdirat(&parent, &name, PRIVATE_DIR)?;
    let stage = open_beneath(&parent, Path::new(&name), DIR_FLAGS, true)?;
    let result = (|| -> Result<()> {
        let mut budget = MAX_TOTAL;
        let mut dirs = BTreeSet::new();
        for entry in files {
            let mut file = create_file(&stage, entry.path, &mut dirs)?;
            if let Some(original) = entry.source {
                ensure!(
                    hash_file(source, original, &mut budget, Some(file))? == entry.sha256,
                    crate::l10n::cli_format("tolab-source-changed", &[("original", format!("{original:?}"))])
                );
            } else {
                file.write_all(plan.generated[entry.path].as_bytes())?;
                file.sync_all()?;
            }
        }
        let mut file = create_file(&stage, Path::new(MANIFEST), &mut dirs)?;
        file.write_all(manifest)?;
        file.sync_all()?;
        fs::renameat_with(&parent, &name, &parent, target.name, fs::RenameFlags::NOREPLACE)
            .context(crate::l10n::cli_text("tolab-publish-failed"))?;
        Ok(())
    })();
    if result.is_err() {
        clear_stage(&stage)?;
        fs::unlinkat(&parent, &name, AtFlags::REMOVEDIR)?;
    }
    result
}

pub(crate) fn cli(args: impl IntoIterator<Item = OsString>) -> Result<()> {
    let args: Vec<_> = args.into_iter().collect();
    let usage = crate::l10n::cli_text("tolab-usage");
    if args == ["--help"] {
        println!("{usage}");
        return Ok(());
    }
    let (source_path, dest, approved) = match args.as_slice() {
        [source, dest] => (source, dest, None),
        [source, dest, apply, plan, id] if apply == "--apply" && plan == "--plan" => {
            (source, dest, Some(id))
        }
        _ => bail!("{usage}"),
    };
    run(argument_path(source_path.clone())?, argument_path(dest.clone())?, approved.map(OsString::as_os_str), crate::l10n::harness_locale(), &mut std::io::stdout())
}

fn run(source_path: PathBuf, dest: PathBuf, approved: Option<&OsStr>, locale: Locale, output: &mut impl Write) -> Result<()> {
    let (source, chain) = source_root(&source_path)?;
    let target = destination(&source, &chain, &dest)?;
    let plan = plan(&source, &source_path)?;
    let manifest = plan.manifest(&source, &source_path, &dest)?;
    let mut bytes = serde_json::to_vec_pretty(&manifest)?;
    bytes.push(b'\n');
    let id = digest(&bytes);
    writeln!(output, "{}", crate::l10n::format(locale, "tolab-plan", &[("source_path", format!("{source_path:?}")), ("dest", format!("{dest:?}")), ("id", id.to_string())]))?;
    for (old, new) in &plan.projects {
        writeln!(output, "{}", crate::l10n::format(locale, "tolab-deck", &[("old", format!("{old:?}")), ("new", format!("{new:?}"))]))?;
    }
    for (target, source) in &plan.copies {
        writeln!(output, "{}", crate::l10n::format(locale, "tolab-copy", &[("source", format!("{source:?}")), ("target", format!("{target:?}"))]))?;
    }
    for path in plan.generated.keys() {
        writeln!(output, "{}", crate::l10n::format(locale, "tolab-create", &[("path", format!("{path:?}"))]))?;
    }
    let path = Path::new(MANIFEST);
    writeln!(output, "{}", crate::l10n::format(locale, "tolab-create", &[("path", format!("{path:?}"))]))?;
    for message in &plan.warnings {
        let warning = crate::l10n::render(locale, message);
        writeln!(output, "{}", crate::l10n::format(locale, "tolab-review", &[("warning", warning.to_string())]))?;
    }
    for path in &plan.unmapped {
        writeln!(output, "{}", crate::l10n::format(locale, "tolab-unmapped", &[("path", format!("{path:?}"))]))?;
    }
    ensure!(!plan.projects.is_empty(), crate::l10n::cli_text("tolab-no-manuscript"));
    let Some(approved) = approved else {
        if target.existing.is_some() {
            writeln!(output, "{}", crate::l10n::format(locale, "tolab-destination-exists", &[]))?;
        }
        writeln!(output, "{}", crate::l10n::format(locale, "tolab-preview-only", &[("id", id.to_string())]))?;
        return Ok(());
    };
    ensure!(approved == OsStr::new(&id), crate::l10n::cli_text("tolab-approval-required"));
    if let Some(existing) = target.existing {
        manifest_matches(&existing, &bytes, &manifest.files)?;
        writeln!(output, "{}", crate::l10n::format(locale, "tolab-already-applied", &[]))?;
        return Ok(());
    }
    write_workspace(&source, target, &plan, &manifest.files, &bytes)?;
    writeln!(output, "{}", crate::l10n::format(locale, "tolab-created", &[]))?;
    Ok(())
}

#[cfg(test)]
mod tests;
