use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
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

mod review;
mod selection;
mod trees;

const MANIFEST: &str = "tolab-manifest.json";
const MAX_DEPTH: usize = 64;
const MAX_FILE: u64 = 1024 * 1024 * 1024;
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
    Skipped(&'static str),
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
        name_key(name).split('.').next().unwrap_or_default(),
        "threads" | "thread" | "inbox" | "memos" | "memo" | "diary"
    ) || name.eq_ignore_ascii_case(".fuzukue")
}

fn exclusion(name: &str) -> Option<&'static str> {
    if saved_data(name) {
        Some("tolab-skip-records")
    } else if matches!(name, ".lake" | ".temp") {
        Some("tolab-skip-generated")
    } else if name.starts_with('.') {
        Some("tolab-skip-hidden")
    } else if matches!(name_key(name).as_str(),
        "node_modules" | "vendor" | "target" | "_build" | "dist" | "__pycache__" | "_minted"
    ) || name.starts_with("_minted-") {
        Some("tolab-skip-generated")
    } else {
        None
    }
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

fn children(dir: &OwnedFd) -> Result<impl Iterator<Item = Result<(OsString, FileType, u64)>> + '_> {
    Ok(Dir::read_from(dir)?.filter_map(move |entry| {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => return Some(Err(error.into())),
        };
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            return None;
        }
        Some(fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW).map(|stat| {
            (OsStr::from_bytes(name.to_bytes()).to_owned(), FileType::from_raw_mode(stat.st_mode), stat.st_size as u64)
        }).map_err(Into::into))
    }))
}

fn scan(dir: &OwnedFd, prefix: &Path, depth: usize, inventory: &mut Inventory, source: bool) -> Result<()> {
    for child in children(dir)? {
        let (name, file_type, bytes) = child?;
        let Some(utf8) = name.to_str() else {
            // A byte-escaped path in the preview identifies the excluded entry.
            let path = prefix.join(format!("{name:?}"));
            inventory.insert(path, Kind::Skipped("tolab-skip-encoding"));
            continue;
        };
        let path = prefix.join(&name);
        // A repeated apply checks the one generated marker without scanning app records.
        let reason = if source {
            trees::exclusion(&path, file_type).or_else(|| {
                if trees::keep_ignore(&path, file_type) { None } else { exclusion(utf8) }
            }).or_else(|| {
                (depth > MAX_DEPTH).then_some("tolab-skip-depth")
            }).or_else(|| {
                (utf8.chars().any(char::is_control) || utf8.contains('\\')).then_some("tolab-skip-encoding")
            })
        } else if (prefix == Path::new(workspace_layout::PRIVATE)
            && (path != Path::new(workspace_layout::VERSION) || file_type != FileType::RegularFile))
            || (saved_data(utf8) && path != Path::new(workspace_layout::PRIVATE))
            || depth > MAX_DEPTH + 8
        {
            Some("tolab-skip-records")
        } else {
            None
        };
        let kind = if let Some(reason) = reason {
            Kind::Skipped(reason)
        } else {
            match file_type {
                FileType::Directory => Kind::Directory,
                FileType::RegularFile if bytes <= MAX_FILE => Kind::File,
                FileType::RegularFile => Kind::Skipped("tolab-skip-large"),
                _ => Kind::Skipped("tolab-skip-special"),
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

fn hash_file(root: &OwnedFd, path: &Path, output: Option<File>) -> Result<FileState> {
    let mut input = regular_file(root, path)?;
    let executable = input.metadata()?.permissions().mode() & 0o100 != 0;
    let mut remaining = MAX_FILE;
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
        hasher.update(&chunk[..n]);
        if let Some(file) = output.as_mut() {
            file.write_all(&chunk[..n])?;
        }
    }
    if let Some(file) = output {
        if executable {
            file.set_permissions(std::fs::Permissions::from_mode(0o700))?;
        }
        file.sync_all()?;
    }
    Ok(FileState { sha256: format!("{:x}", hasher.finalize()), executable })
}

fn skills(source: &OwnedFd) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    for path in ["skills"] {
        let root = match open_beneath(source, Path::new(path), DIR_FLAGS, true) {
            Ok(root) => root,
            Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => continue,
            Err(error) => return Err(error.into()),
        };
        for child in children(&root)? {
            let (name, kind, _) = child?;
            let Some(name) = name.to_str() else { continue };
            if kind != FileType::Directory || exclusion(name).is_some() {
                continue;
            }
            let dir = open_beneath(&root, Path::new(&name), DIR_FLAGS, true)?;
            if fs::statat(&dir, "SKILL.md", AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile)
            {
                found.insert(name.to_owned());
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
    entries: BTreeMap<PathBuf, PathBuf>,
    copies: BTreeMap<PathBuf, PathBuf>, // destination -> source
    generated: BTreeMap<PathBuf, String>,
    warnings: Vec<LocalizedMessage>,
    unmapped: BTreeMap<PathBuf, &'static str>,
    skills: BTreeSet<String>,
}

fn plan(source: &OwnedFd, source_path: &Path) -> Result<Plan> {
    let mut inventory = Inventory::new();
    scan(source, Path::new(""), 1, &mut inventory, true)?;
    let mut plan = Plan::default();
    selection::papers(source, source_path, &inventory, &mut plan)?;
    selection::references(&inventory, &mut plan);
    trees::select(&inventory, &mut plan)?;
    plan.projects.sort();
    selection::harnesses(source, &mut plan)?;
    trees::link_research(source, &inventory, &mut plan)?;
    plan.skills = skills(source)?;
    let mut config = "title = \"lab\"\n".to_owned();
    trees::configure_lean(source, &inventory, &mut plan, &mut config)?;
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
    let ignore_path = Path::new(".gitignore");
    let original_ignore = if plan.copies.keys().any(|path| path.starts_with("website"))
        && inventory.get(ignore_path) == Some(&Kind::File)
    {
        trees::read_config(source, ignore_path)?
    } else {
        None
    };
    let ignore = match &original_ignore {
        Some(original) => format!("{original}\n{}", workspace_layout::IGNORE_RULES),
        None => workspace_layout::IGNORE_RULES.to_owned(),
    };
    plan.generated.insert(ignore_path.into(), ignore);
    plan.generated.insert(workspace_layout::VERSION.into(), workspace_layout::VERSION_CONTENT.into());
    let copied: BTreeSet<_> = plan.copies.values().collect();
    plan.unmapped = inventory.into_iter().filter_map(|(path, kind)| {
        if copied.contains(&path) || path == ignore_path && original_ignore.is_some() {
            return None;
        }
        let reason = match kind {
            Kind::Directory => return None,
            Kind::File if components(&path).any(|part| part == "build" || part == "output")
                && !extension(&path, "pdf") => "tolab-skip-generated",
            Kind::File => "tolab-skip-unmapped",
            Kind::Skipped(reason) => reason,
        };
        Some((path, reason))
    }).collect();
    Ok(plan)
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(PartialEq, Eq, Serialize)]
struct FileState {
    sha256: String,
    #[serde(skip_serializing_if = "is_false")]
    executable: bool,
}

#[derive(Serialize)]
struct Entry<'a> {
    path: &'a Path,
    source: Option<&'a Path>,
    #[serde(flatten)]
    state: FileState,
}

#[derive(Serialize)]
struct Manifest<'a> {
    version: u32,
    source: &'a Path,
    destination: &'a Path,
    files: Vec<Entry<'a>>,
    unmapped: &'a BTreeMap<PathBuf, &'static str>,
    skills: &'a BTreeSet<String>,
    projects: &'a [(PathBuf, PathBuf)],
    entries: &'a BTreeMap<PathBuf, PathBuf>,
    warnings: &'a [LocalizedMessage],
}

impl Plan {
    fn manifest<'a>(&'a self, source: &OwnedFd, source_path: &'a Path, dest: &'a Path) -> Result<Manifest<'a>> {
        let mut files = Vec::with_capacity(self.copies.len() + self.generated.len());
        for (path, original) in &self.copies {
            files.push(Entry { path, source: Some(original), state: hash_file(source, original, None)? });
        }
        for (path, data) in &self.generated {
            files.push(Entry {
                path, source: None,
                state: FileState { sha256: digest(data.as_bytes()), executable: false },
            });
        }
        Ok(Manifest {
            version: 1,
            source: source_path,
            destination: dest,
            files,
            unmapped: &self.unmapped,
            skills: &self.skills,
            projects: &self.projects,
            entries: &self.entries,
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
    for entry in files {
        let path = entry.path;
        paths.insert(nfc(text(entry.path)), Kind::File);
        for parent in entry.path.ancestors().skip(1).take_while(|p| !p.as_os_str().is_empty()) {
            paths.insert(nfc(text(parent)), Kind::Directory);
        }
        ensure!(
            hash_file(root, entry.path, None)? == entry.state,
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
    for child in children(dir)? {
        let (name, kind, _) = child?;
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
        let mut dirs = BTreeSet::new();
        for entry in files {
            let mut file = create_file(&stage, entry.path, &mut dirs)?;
            if let Some(original) = entry.source {
                ensure!(
                    hash_file(source, original, Some(file))? == entry.state,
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
    for (tex, pdf) in &plan.entries {
        writeln!(output, "{}", crate::l10n::format(locale, "tolab-entry", &[("tex", format!("{tex:?}")), ("pdf", format!("{pdf:?}"))]))?;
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
    for (path, reason) in &plan.unmapped {
        writeln!(output, "{}", crate::l10n::format(locale, "tolab-unmapped", &[
            ("path", format!("{path:?}")), ("reason", locale.text(reason).to_owned())
        ]))?;
    }
    let Some(approved) = approved else {
        if target.existing.is_some() {
            writeln!(output, "{}", crate::l10n::format(locale, "tolab-destination-exists", &[]))?;
        }
        writeln!(output, "{}", crate::l10n::format(locale, "tolab-preview-only", &[("id", id.to_string())]))?;
        return Ok(());
    };
    ensure!(!plan.copies.is_empty(), crate::l10n::cli_text("tolab-no-material"));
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
