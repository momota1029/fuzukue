use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, BufReader},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use fuzukue_proto::{
    SourceCardBlock, SourceCardBlockReason, SourceCardBody, SourceCardDiagnostic, SourceCardDiagnosticKind,
    SourceCardIndex, SourceCardKind, SourceCardMissing, SourceCardObservation, SourceCardSection,
    SourceCardSeverity, SourceCardSpan, SourceCardStatus, SourceCardsIssue, SourceCardsIssueKind as Issue,
    SourceRange,
};
use sha2::{Digest, Sha256};
use tojihimo::{
    ByteRange, UnitKind,
    publication::{StagedJson, sync_directory},
    tex::{DiagnosticKind, ScanOptions, Severity, TexDiagnostic, scan_tex_with_options},
    v3::{self, Block, BlockReason, ConfirmedMap, CurrentView, Patch, UnitStatus},
};

use super::manuscript_macros;
use super::snapshot::{SourceRevision, Unit, View};

mod migration;
mod relink;

pub(super) struct Scan {
    pub(super) view: View,
    pub(super) sources: HashSet<PathBuf>,
    pub(super) macro_paths: HashSet<PathBuf>,
}

pub(super) struct Failure {
    pub(super) issue: SourceCardsIssue,
}

impl Failure {
    pub(super) fn new(kind: Issue, detail: impl std::fmt::Display) -> Self {
        Self {
            issue: SourceCardsIssue { kind, message: detail.to_string(), diagnostics: Vec::new() },
        }
    }
}

struct PairPaths {
    map: PathBuf,
    patch: PathBuf,
    lock: PathBuf,
}

impl PairPaths {
    fn for_root(root: &Path, repository: &Path, mut directory: PathBuf, create: bool) -> anyhow::Result<Self> {
        let relative = root.strip_prefix(repository)?;
        let name = relative.file_name().and_then(|name| name.to_str())
            .ok_or_else(|| anyhow::anyhow!("expected a UTF-8 manuscript file name"))?;
        // Directory names end with '~', so files and directories have disjoint names.
        for component in relative.parent().unwrap().iter() {
            let mut name = component.to_owned();
            name.push("~");
            directory.push(name);
            if create {
                ensure_directory(&directory)?;
            } else {
                anyhow::ensure!(fs::symlink_metadata(&directory)?.is_dir());
            }
        }
        let stem = match name.strip_suffix(".tex") {
            Some(stem) if stem.starts_with('~') => format!("~{stem}"),
            Some(stem) => stem.to_owned(),
            None => format!("~file-{name}"),
        };
        Ok(Self {
            map: directory.join(format!("{stem}.map")),
            patch: directory.join(format!("{stem}.patch")),
            lock: directory.join(format!("{stem}.map.lock")),
        })
    }

    fn tracked(&self, repository: &Path) -> anyhow::Result<bool> {
        let mut git = git_at(repository);
        git.args(["--literal-pathspecs", "ls-files", "-z", "--"]);
        for path in [&self.map, &self.patch] {
            let relative = path.strip_prefix(repository)?;
            git.arg(relative);
            // The legacy paths may still be in the index until the move is committed.
            git.arg(Path::new(migration::LEGACY_DIR).join(relative.strip_prefix(migration::STATE_DIR)?));
        }
        let output = git.output()?;
        anyhow::ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        Ok(!output.stdout.is_empty())
    }
}

fn ensure_directory(path: &Path) -> anyhow::Result<()> {
    match fs::create_dir(path) {
        Ok(()) => Ok(sync_directory(path.parent().unwrap())?),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists
            && fs::symlink_metadata(path)?.is_dir() => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn open_lock(path: &Path) -> io::Result<File> {
    use rustix::fs::OFlags;
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "expected a regular lock file"));
    }
    Ok(file)
}

fn git_at(directory: &Path) -> Command {
    let mut git = Command::new("git");
    git.current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
    git
}

fn repository(root: &Path) -> anyhow::Result<PathBuf> {
    let output = git_at(root.parent().unwrap()).args(["rev-parse", "--show-toplevel"]).output()?;
    anyhow::ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let path = std::str::from_utf8(&output.stdout)?.trim_end_matches(['\r', '\n']);
    anyhow::ensure!(!path.is_empty(), "Git returned an empty worktree path");
    Ok(Path::new(path).canonicalize()?)
}

fn ignored_root(repository: &Path, root: &Path) -> anyhow::Result<bool> {
    let output = git_at(repository).args(["check-ignore", "--quiet", "--"]).arg(root).output()?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => anyhow::bail!("{}", String::from_utf8_lossy(&output.stderr)),
    }
}

fn scan_failure(root: &Path, repository: &Path, options: &ScanOptions, detail: impl std::fmt::Display) -> Failure {
    let scan = scan_tex_with_options(root, "diagnostics", options);
    let root_dir = root.parent().unwrap().strip_prefix(repository).unwrap();
    let mut failure = Failure::new(Issue::Scan, detail);
    failure.issue.diagnostics = scan.diagnostics.iter()
        .filter(|item| item.path.strip_prefix(repository).is_ok_and(|path| !super::protected_path(path)))
        .map(|item| wire_diagnostic(repository, root_dir, item)).collect();
    failure
}

// The CLI locks the open file and leaves its directory entry in place.
struct MapLock {
    file: File,
}

impl MapLock {
    fn acquire(path: &Path) -> Result<Self, Failure> {
        const LOCK_WAIT: Duration = Duration::from_millis(250);
        const LOCK_RETRY: Duration = Duration::from_millis(10);

        let deadline = Instant::now() + LOCK_WAIT;
        Self::acquire_with_retry(path, || {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            thread::sleep(remaining.min(LOCK_RETRY));
            Instant::now() < deadline
        })
    }

    fn acquire_with_retry(path: &Path, mut wait_for_retry: impl FnMut() -> bool) -> Result<Self, Failure> {
        let file = open_lock(path).map_err(|error| Failure::new(Issue::Storage, error))?;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { file }),
                Err(TryLockError::WouldBlock) if wait_for_retry() => continue,
                Err(TryLockError::WouldBlock) => return Err(Failure::new(Issue::Locked, path.display())),
                Err(TryLockError::Error(error)) => return Err(Failure::new(Issue::Storage, error)),
            }
        }
    }
}

impl Drop for MapLock {
    fn drop(&mut self) {
        // A concurrent fork can retain the file description until the child execs.
        let _ = self.file.unlock();
    }
}

fn existing_file(path: &Path) -> Result<Option<File>, Failure> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.is_file() => File::open(path).map(Some)
            .map_err(|error| Failure::new(Issue::Storage, error)),
        Ok(_) => Err(Failure::new(Issue::InvalidState, format_args!("expected a regular file: {}", path.display()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Failure::new(Issue::Storage, error)),
    }
}

pub(super) fn refresh(
    root: &Path, build_bbl: Option<&Path>, has_pair: bool, speculative: bool, mut watch: impl FnMut(&Path),
    superseded: impl FnOnce(&HashSet<PathBuf>) -> bool,
    mut published: impl FnMut(&Path),
) -> Result<Option<Scan>, Failure> {
    let started = Instant::now();
    if root.canonicalize().ok().as_deref() != Some(root) {
        return Err(Failure::new(Issue::Scan, "The manuscript file is missing or has moved."));
    }
    let repository = repository(root).map_err(|error| Failure::new(Issue::Repository, error))?;
    let relative = root.strip_prefix(&repository).map_err(|error| Failure::new(Issue::Repository, error))?;
    if super::protected_path(relative) {
        return Err(Failure::new(Issue::Scan, "the manuscript root is protected workspace data"));
    }
    if ignored_root(&repository, root).map_err(|error| Failure::new(Issue::Repository, error))? {
        return Err(Failure::new(Issue::Scan, "Source cards are unavailable for a Git-ignored manuscript root."));
    }
    let root_dir = relative.parent().unwrap();
    let options = ScanOptions { base: Some(repository.clone()) };
    let directory = if speculative {
        let directory = repository.join(migration::STATE_DIR);
        if directory.canonicalize().ok().as_ref() != Some(&directory) {
            return Ok(None);
        }
        directory
    } else {
        migration::prepare(&repository)?
    };
    let paths = PairPaths::for_root(root, &repository, directory, !speculative)
        .map_err(|error| Failure::new(Issue::Storage, error))?;
    watch(&paths.map);
    watch(&paths.patch);
    let locking = Instant::now();
    // The speculative pass reads existing files only. It never holds the writer's lock.
    let _lock = if speculative { None } else { Some(MapLock::acquire(&paths.lock)?) };
    crate::workspace_switch::phase("tojihimo_map_lock", locking);
    let lock_ms = locking.elapsed().as_secs_f64() * 1000.0;
    let (map, saved, initializing) = match (existing_file(&paths.map)?, existing_file(&paths.patch)?) {
        (Some(map), Some(patch)) => {
            if speculative {
                const MAX_PAIR_BYTES: u64 = 32 * 1024 * 1024;
                let bytes = |file: &File| file.metadata().map_or(u64::MAX, |info| info.len());
                if bytes(&map).saturating_add(bytes(&patch)) > MAX_PAIR_BYTES {
                    return Ok(None);
                }
            }
            let map: ConfirmedMap = serde_json::from_reader(BufReader::new(map))
                .map_err(|error| Failure::new(Issue::InvalidState, format_args!("{}: {error}", paths.map.display())))?;
            let patch: Patch = serde_json::from_reader(BufReader::new(patch))
                .map_err(|error| Failure::new(Issue::InvalidState, format_args!("{}: {error}", paths.patch.display())))?;
            map.validate().map_err(|error| Failure::new(Issue::InvalidState, error))?;
            let recovered = v3::recover(&map, &patch).map_err(|error| Failure::new(Issue::BaseMismatch, error))?;
            let map = if let Some(recovered) = recovered {
                if speculative {
                    return Ok(None);
                }
                // Complete a validated CLI transaction while holding its lock.
                StagedJson::new(&paths.map, &recovered)
                    .and_then(StagedJson::publish_synced)
                    .map_err(|error| Failure::new(Issue::Storage, error))?;
                published(&paths.map);
                recovered
            } else {
                map
            };
            patch.validate(&map).map_err(|error| Failure::new(Issue::InvalidState, error))?;
            (map, patch, false)
        }
        (None, None) if !has_pair && !speculative => {
            if paths.tracked(&repository).map_err(|error| Failure::new(Issue::Repository, error))? {
                return Err(Failure::new(Issue::InvalidState, "the tracked map/patch pair is missing"));
            }
            let map = ConfirmedMap::default();
            let patch = Patch::empty(&map).map_err(|error| Failure::new(Issue::InvalidState, error))?;
            (map, patch, true)
        }
        _ => return Err(Failure::new(Issue::InvalidState, "the canonical map/patch pair is incomplete")),
    };

    let read_ms = started.elapsed().as_secs_f64() * 1000.0;
    let mut macro_paths = HashSet::from([root.to_owned(), paths.map.clone(), paths.patch.clone()]);
    watch(root);
    let macros = manuscript_macros::collect(root, &repository, |path| {
        if macro_paths.insert(path.to_owned()) {
            watch(path);
        }
    });
    let reconciling = Instant::now();
    let current = v3::current_with_options(&map, &saved, root, &options)
        .map_err(|error| scan_failure(root, &repository, &options, error))?;
    let current_ms = reconciling.elapsed().as_secs_f64() * 1000.0;
    let mut sources = HashSet::new();
    for source in &current.snapshot.sources {
        let path = Path::new(&source.path);
        if super::protected_path(path) {
            return Err(Failure::new(Issue::Scan, "the scan included protected workspace data"));
        }
        let path = repository.join(path);
        if macro_paths.insert(path.clone()) {
            watch(&path);
        }
        sources.insert(path);
    }
    if speculative {
        const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
        let source_bytes = current.snapshot.sources.iter().fold(0_usize, |bytes, source| {
            bytes.saturating_add(source.original_text.len())
        });
        if source_bytes > MAX_SOURCE_BYTES {
            return Ok(None);
        }
    } else {
        for diagnostic in &current.diagnostics {
            tracing::debug!(path = %root.display(), %diagnostic, "Tojihimo reconciliation");
        }
    }
    let diagnostics: Vec<_> = current.procedure.as_ref().and_then(|procedure| procedure.tex_scan.as_ref())
        .into_iter().flat_map(|scan| &scan.diagnostics)
        .filter(|diagnostic| diagnostic.severity != Severity::Info).collect();
    // A malformed construct can be shown as an unassigned unit. An incomplete
    // manuscript would instead make absent units look like deletions.
    if !sources.contains(root) || diagnostics.iter().any(|item| {
        incomplete_source_set(item)
            || item.kind == DiagnosticKind::Incomplete && item.message == r"missing \begin{document}"
    }) {
        let mut failure = Failure::new(Issue::Scan, "Tojihimo did not read a complete manuscript.");
        failure.issue.diagnostics = diagnostics.into_iter()
            .map(|item| wire_diagnostic(&repository, root_dir, item)).collect();
        return Err(failure);
    }
    let repaired = relink::refresh(&map, &saved, &current, root, &options);
    let current = repaired.as_ref().unwrap_or(&current);
    let projecting = Instant::now();
    let diagnostics = diagnostics.into_iter()
        .map(|item| wire_diagnostic(&repository, root_dir, item)).collect();
    let from_empty_map = map.units.is_empty() && map.retired.is_empty();
    let newest_source = macro_paths.iter()
        .filter(|path| sources.contains(*path) || crate::tex_editor::is_source(path))
        .filter_map(|path| path.metadata().ok()?.modified().ok())
        .max();
    let aux = super::numbers::Aux::load(root, build_bbl, &repository, newest_source, |path| {
        if macro_paths.insert(path.to_owned()) {
            watch(path);
        }
    });
    let numbering = super::numbers::Numbering::collect(&current.snapshot, aux.as_ref());
    let mut view = project_view(current, diagnostics, from_empty_map, &repository, root_dir, &numbering);
    view.math_macros = macros;
    let source_texts = current.snapshot.sources.iter().map(|source| {
        (repository.join(&source.path), source.original_text.as_str())
    });
    let resources_started = Instant::now();
    view.resources = super::resources::collect(root, build_bbl, &repository, source_texts, |path| {
        if macro_paths.insert(path.to_owned()) {
            watch(path);
        }
    });
    Arc::make_mut(&mut view.resources).stale_numbers = numbering.stale;
    let resources_ms = resources_started.elapsed().as_secs_f64() * 1000.0;
    let project_ms = projecting.elapsed().as_secs_f64() * 1000.0;
    let changed = saved != current.patch && !unchanged_legacy_patch(&map, &saved, current, root, root_dir);
    if superseded(&sources) {
        return Ok(None);
    }

    if speculative && changed {
        return Ok(None);
    }
    let saving = Instant::now();
    if initializing {
        // Stage both before exposing either. A crash between the two publishes
        // leaves an incomplete pair, which a later open reports without repair.
        let map = StagedJson::new(&paths.map, &map).map_err(|error| Failure::new(Issue::Storage, error))?;
        let patch = StagedJson::new(&paths.patch, &current.patch).map_err(|error| Failure::new(Issue::Storage, error))?;
        map.publish_new().map_err(|error| Failure::new(Issue::Storage, error))?;
        published(&paths.map);
        patch.publish_new().map_err(|error| Failure::new(Issue::Storage, error))?;
        published(&paths.patch);
    } else if changed {
        StagedJson::new(&paths.patch, &current.patch)
            .and_then(StagedJson::publish_synced)
            .map_err(|error| Failure::new(Issue::Storage, error))?;
        published(&paths.patch);
    }

    let persist_ms = saving.elapsed().as_secs_f64() * 1000.0;
    tracing::info!(target: "workspace_switch", phase = "tojihimo_scan", units = view.units.len(),
        read_ms, lock_ms, current_ms, project_ms, resources_ms, persist_ms,
        patch_written = initializing || changed, "source cards scan timings");
    Ok(Some(Scan { view, sources, macro_paths }))
}

// Keep an unchanged pre-base patch byte-for-byte. The legacy scan only
// compares patches when it saw the same source files as the worktree scan.
fn unchanged_legacy_patch(
    map: &ConfirmedMap, saved: &Patch, current: &CurrentView, root: &Path, root_dir: &Path,
) -> bool {
    if !saved.path_prefix.is_empty() || current.patch.path_prefix.is_empty()
        || current.snapshot.sources.iter().any(|source| !Path::new(&source.path).starts_with(root_dir))
    {
        return false;
    }
    let Ok((legacy, patch)) = v3::refresh(map, saved, root) else { return false };
    patch == *saved && legacy.snapshot().sources.len() == current.snapshot.sources.len()
        && legacy.snapshot().sources.iter().zip(&current.snapshot.sources).all(|(old, new)| {
            root_dir.join(&old.path) == Path::new(&new.path) && old.original_text == new.original_text
        })
        && legacy.procedure().and_then(|procedure| procedure.tex_scan.as_ref()).is_some_and(|scan| {
            !scan.diagnostics.iter().any(incomplete_source_set)
        })
}

fn incomplete_source_set(diagnostic: &TexDiagnostic) -> bool {
    diagnostic.severity == Severity::Error && matches!(
        diagnostic.kind,
        DiagnosticKind::Io | DiagnosticKind::InvalidUtf8 | DiagnosticKind::InvalidInput
            | DiagnosticKind::InvalidBase | DiagnosticKind::InputCycle | DiagnosticKind::Limit
    )
}

fn project_view(
    current: &CurrentView, diagnostics: Vec<SourceCardDiagnostic>, from_empty_map: bool,
    repository: &Path, root_dir: &Path, numbering: &super::numbers::Numbering,
) -> View {
    let source_paths: HashMap<_, _> = current.snapshot.sources.iter().map(|source| (
        source.path.as_str(),
        (source.original_text.as_str(), manuscript_relative(root_dir, Path::new(&source.path))),
    )).collect();
    let mut unassigned = HashMap::new();
    let units: Vec<_> = current.units.iter().map(|unit| {
        let data = &current.snapshot.units[unit.unit_index];
        let hash = data.content_hash.as_str();
        let id = unit.id.as_ref().map(|id| id.as_str().to_owned());
        let key = id.clone().unwrap_or_else(|| {
            let count = unassigned.entry(hash).or_insert(0);
            *count += 1;
            format!("unassigned/{hash}/{count}")
        });
        let text: String = unit.positions.iter().map(|span| {
            &source_paths[span.source_path.as_str()].0[span.range.start..span.range.end]
        }).collect();
        let spans: Vec<_> = unit.positions.iter().map(|span| {
            wire_span(&source_paths[span.source_path.as_str()].1, &span.range)
        }).collect();
        let index = SourceCardIndex {
            key: key.clone(), id, kind: wire_kind(data.kind),
            section_path: unit.section_path.iter().map(|section| SourceCardSection {
                id: section.id.as_ref().map(|id| id.as_str().to_owned()),
                command: section.level.command().to_owned(),
                title: section.title.clone(),
            }).collect(),
            statuses: unit.statuses.iter().copied().map(wire_status).collect(),
            entry_key: unit.entry_key.as_ref().map(|id| id.as_str().to_owned()),
            content_hash: hash.to_owned(),
            bytes: text.len(),
            revision: unit_revision(&text, &spans),
            first_span: spans.first().cloned(),
            extra_spans: spans.iter().skip(1).cloned().collect(),
            numbers: numbering.for_card(&data.spans),
        };
        Unit { index: Arc::new(index), body: Arc::new(SourceCardBody { key, text, spans }) }
    }).collect();
    let missing = current.missing.iter().map(|item| SourceCardMissing {
        id: item.unit.id.as_str().to_owned(),
        kind: wire_kind(item.unit.kind),
        text: item.unit.text(),
        status: wire_status(item.status),
        entry_key: item.entry_key.as_str().to_owned(),
        successor: item.successor.as_ref().map(|id| id.as_str().to_owned()),
    }).collect();
    let blocked = current.patch.entries.iter()
        .flat_map(|(key, entry)| entry.blocks.iter().map(move |block| wire_block(Some(key.as_str()), block)))
        .chain(current.patch.unkeyed.iter().map(|block| wire_block(None, block))).collect();
    let pending_count = current.patch.entries.len() + current.patch.unkeyed.len()
        + current.units.iter().filter(|unit| unit.id.is_none() && unit.blocks.is_empty()).count();
    let source_revisions = source_paths.into_values().map(|(text, path)| (
        path,
        SourceRevision { bytes: text.len(), hash: Sha256::digest(text.as_bytes()).into() },
    )).collect();
    let initial_additions = from_empty_map && !units.is_empty() && pending_count == units.len()
        && units.iter().all(|unit| unit.index.statuses == [SourceCardStatus::Added]);
    View { units, missing, blocked, diagnostics, pending_count, initial_additions, source_revisions,
        repository: repository.to_owned(), math_macros: Arc::default(), resources: Arc::default() }
}

fn unit_revision(text: &str, spans: &[SourceCardSpan]) -> String {
    let mut revision = Sha256::new();
    revision.update((text.len() as u64).to_le_bytes());
    revision.update(text.as_bytes());
    for span in spans {
        revision.update((span.path.len() as u64).to_le_bytes());
        revision.update(span.path.as_bytes());
        revision.update((span.range.start as u64).to_le_bytes());
        revision.update((span.range.end as u64).to_le_bytes());
    }
    format!("{:x}", revision.finalize())
}

fn wire_block(key: Option<&str>, block: &Block) -> SourceCardBlock {
    SourceCardBlock {
        entry_key: key.map(str::to_owned),
        reason: match block.reason {
            BlockReason::Unresolved => SourceCardBlockReason::Unresolved,
            BlockReason::PendingDamage => SourceCardBlockReason::PendingDamage,
        },
        retained: block.retained.iter().map(|unit| unit.id.as_str().to_owned()).collect(),
        observed: block.observed.iter().map(|unit| SourceCardObservation {
            kind: wire_kind(unit.kind),
            text: unit.fragments.iter().map(|fragment| fragment.text.as_str()).collect(),
        }).collect(),
    }
}

fn wire_span(path: &str, range: &ByteRange) -> SourceCardSpan {
    SourceCardSpan { path: path.to_owned(), range: SourceRange { start: range.start, end: range.end } }
}

fn manuscript_relative(root_dir: &Path, source: &Path) -> String {
    let (depth, suffix) = root_dir.ancestors().enumerate()
        .find_map(|(depth, dir)| source.strip_prefix(dir).ok().map(|suffix| (depth, suffix)))
        .expect("worktree-relative paths share the worktree");
    "../".repeat(depth) + &super::wire_path(suffix)
}

fn wire_diagnostic(repository: &Path, root_dir: &Path, item: &TexDiagnostic) -> SourceCardDiagnostic {
    let path = item.path.strip_prefix(repository).map_or_else(
        |_| String::new(),
        |source| manuscript_relative(root_dir, source),
    );
    SourceCardDiagnostic {
        span: wire_span(&path, &item.range),
        message: item.message.clone(),
        kind: match item.kind {
            DiagnosticKind::Io => SourceCardDiagnosticKind::Io,
            DiagnosticKind::InvalidUtf8 => SourceCardDiagnosticKind::InvalidUtf8,
            DiagnosticKind::InvalidInput | DiagnosticKind::InvalidBase => SourceCardDiagnosticKind::InvalidInput,
            DiagnosticKind::InputCycle => SourceCardDiagnosticKind::InputCycle,
            DiagnosticKind::Incomplete => SourceCardDiagnosticKind::Incomplete,
            DiagnosticKind::Unsupported => SourceCardDiagnosticKind::Unsupported,
            DiagnosticKind::SkippedLatexdiff => SourceCardDiagnosticKind::SkippedLatexdiff,
            DiagnosticKind::Limit => SourceCardDiagnosticKind::Limit,
        },
        severity: match item.severity {
            Severity::Error => SourceCardSeverity::Error,
            Severity::Warning => SourceCardSeverity::Warning,
            Severity::Info => SourceCardSeverity::Info,
        },
    }
}

fn wire_kind(kind: UnitKind) -> SourceCardKind {
    match kind {
        UnitKind::Paragraph => SourceCardKind::Paragraph,
        UnitKind::Theorem => SourceCardKind::Theorem,
        UnitKind::Proof => SourceCardKind::Proof,
        UnitKind::Figure => SourceCardKind::Figure,
        UnitKind::Heading => SourceCardKind::Heading,
        UnitKind::Frame => SourceCardKind::Frame,
    }
}

fn wire_status(status: UnitStatus) -> SourceCardStatus {
    match status {
        UnitStatus::Confirmed => SourceCardStatus::Confirmed,
        UnitStatus::Added => SourceCardStatus::Added,
        UnitStatus::Changed => SourceCardStatus::Changed,
        UnitStatus::Moved => SourceCardStatus::Moved,
        UnitStatus::SplitChild => SourceCardStatus::SplitChild,
        UnitStatus::SplitParent => SourceCardStatus::SplitParent,
        UnitStatus::MergeSurvivor => SourceCardStatus::MergeSurvivor,
        UnitStatus::MergeRetired => SourceCardStatus::MergeRetired,
        UnitStatus::Deleted => SourceCardStatus::Deleted,
        UnitStatus::Blocked => SourceCardStatus::Blocked,
    }
}

#[cfg(test)]
mod tests {
    use super::{open_lock, MapLock, TryLockError};

    #[test]
    fn map_lock_releases_with_a_duplicated_descriptor_still_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.map.lock");
        let guard = MapLock::acquire(&path).unwrap_or_else(|failure| panic!("{:?}", failure.issue));
        // A forked child would retain a reference to the same open file description.
        let inherited = guard.file.try_clone().unwrap();
        let contender = open_lock(&path).unwrap();
        assert!(matches!(contender.try_lock(), Err(TryLockError::WouldBlock)));

        drop(guard);
        contender.try_lock().unwrap();
        drop(inherited);
    }

    #[test]
    fn map_lock_retries_transient_contention() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.map.lock");
        let external = open_lock(&path).unwrap();
        external.try_lock().unwrap();

        let mut retried = false;
        let _guard = MapLock::acquire_with_retry(&path, || {
            // Release only after the first acquisition attempt detects contention.
            assert!(!retried, "the lock should be free after one retry");
            retried = true;
            external.unlock().unwrap();
            true
        })
        .unwrap_or_else(|failure| panic!("{:?}", failure.issue));
        assert!(retried);
    }
}
