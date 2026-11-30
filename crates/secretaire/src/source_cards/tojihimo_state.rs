use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, BufReader, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Instant,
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
    tex::{DiagnosticKind, Severity, TexDiagnostic, scan_tex},
    v3::{self, Block, BlockReason, ConfirmedMap, CurrentView, Patch, UnitStatus},
};

use super::manuscript_macros;
use super::snapshot::{SourceRevision, Unit, View};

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
    fn for_root(root: &Path, repository: &Path) -> anyhow::Result<Self> {
        let relative = root.strip_prefix(repository)?;
        let name = relative.file_name().and_then(|name| name.to_str())
            .ok_or_else(|| anyhow::anyhow!("expected a UTF-8 manuscript file name"))?;
        let mut directory = repository.join(".tojihimo");
        ensure_directory(&directory)?;
        ignore_lock_files(&directory)?;
        // Directory names end with '~', so files and directories have disjoint names.
        for component in relative.parent().unwrap().iter() {
            let mut name = component.to_owned();
            name.push("~");
            directory.push(name);
            ensure_directory(&directory)?;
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
        let output = git_at(repository)
            .args(["--literal-pathspecs", "ls-files", "-z", "--"])
            .arg(self.map.strip_prefix(repository)?)
            .arg(self.patch.strip_prefix(repository)?)
            .output()?;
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

fn ignore_lock_files(directory: &Path) -> io::Result<()> {
    match OpenOptions::new().write(true).create_new(true).open(directory.join(".gitignore")) {
        Ok(mut file) => {
            file.write_all(b"*.lock\n")?;
            file.sync_all()?;
            sync_directory(directory)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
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

fn scan_failure(root: &Path, detail: impl std::fmt::Display) -> Failure {
    let scan = scan_tex(root, "diagnostics");
    let mut failure = Failure::new(Issue::Scan, detail);
    failure.issue.diagnostics = scan.diagnostics.iter()
        .map(|item| wire_diagnostic(root.parent().unwrap(), item)).collect();
    failure
}

// The CLI locks the open file and leaves its directory entry in place.
struct MapLock {
    _file: File,
}

impl MapLock {
    fn acquire(path: &Path) -> Result<Self, Failure> {
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false)
            .open(path).map_err(|error| Failure::new(Issue::Storage, error))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(Failure::new(Issue::Locked, path.display())),
            Err(TryLockError::Error(error)) => Err(Failure::new(Issue::Storage, error)),
        }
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
    root: &Path, has_pair: bool, mut watch: impl FnMut(&Path),
    superseded: impl FnOnce(&HashSet<PathBuf>) -> bool,
) -> Result<Option<Scan>, Failure> {
    let started = Instant::now();
    let repository = repository(root).map_err(|error| Failure::new(Issue::Repository, error))?;
    if ignored_root(&repository, root).map_err(|error| Failure::new(Issue::Repository, error))? {
        return Err(scan_failure(root, "Source cards are unavailable for a Git-ignored manuscript root."));
    }
    let paths = PairPaths::for_root(root, &repository).map_err(|error| Failure::new(Issue::Storage, error))?;
    let _lock = MapLock::acquire(&paths.lock)?;
    let (map, saved, initializing) = match (existing_file(&paths.map)?, existing_file(&paths.patch)?) {
        (Some(map), Some(patch)) => {
            let map: ConfirmedMap = serde_json::from_reader(BufReader::new(map))
                .map_err(|error| Failure::new(Issue::InvalidState, format_args!("{}: {error}", paths.map.display())))?;
            let patch: Patch = serde_json::from_reader(BufReader::new(patch))
                .map_err(|error| Failure::new(Issue::InvalidState, format_args!("{}: {error}", paths.patch.display())))?;
            map.validate().map_err(|error| Failure::new(Issue::InvalidState, error))?;
            let recovered = v3::recover(&map, &patch).map_err(|error| Failure::new(Issue::BaseMismatch, error))?;
            let map = if let Some(recovered) = recovered {
                // Complete a validated CLI transaction while holding its lock.
                StagedJson::new(&paths.map, &recovered)
                    .and_then(StagedJson::publish_synced)
                    .map_err(|error| Failure::new(Issue::Storage, error))?;
                recovered
            } else {
                map
            };
            patch.validate(&map).map_err(|error| Failure::new(Issue::InvalidState, error))?;
            (map, patch, false)
        }
        (None, None) if !has_pair => {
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
    let mut macro_paths = HashSet::from([root.to_owned()]);
    watch(root);
    let macros = manuscript_macros::collect(root, &repository, |path| {
        if macro_paths.insert(path.to_owned()) {
            watch(path);
        }
    });
    let reconciling = Instant::now();
    // This pinned API runs v3::refresh internally and returns C and its patch from one scan.
    let current = v3::current(&map, &saved, root).map_err(|error| scan_failure(root, error))?;
    let current_ms = reconciling.elapsed().as_secs_f64() * 1000.0;
    for diagnostic in &current.diagnostics {
        tracing::debug!(path = %root.display(), %diagnostic, "Tojihimo reconciliation");
    }
    let base = root.parent().unwrap();
    let sources: HashSet<_> = current.snapshot.sources.iter().map(|source| base.join(&source.path)).collect();
    let diagnostics: Vec<_> = current.procedure.as_ref().and_then(|procedure| procedure.tex_scan.as_ref())
        .into_iter().flat_map(|scan| &scan.diagnostics).filter(|diagnostic| {
            // Tojihimo limits positions to its root directory. A verified
            // macro-only input outside that directory can still supply definitions.
            diagnostic.severity != Severity::Info
                && (diagnostic.kind != DiagnosticKind::InvalidInput
                    || !macros.outside_inputs.contains(&(
                        diagnostic.path.clone(), diagnostic.range.start..diagnostic.range.end,
                    )))
        }).collect();
    for source in &current.snapshot.sources {
        let path = Path::new(&source.path);
        if path.iter().any(|part| [".git", ".fuzukue", ".tojihimo"].iter().any(|reserved| part == *reserved))
            || path.starts_with("threads") || fuzukue_proto::is_thread_save_artifact(path)
        {
            return Err(Failure::new(Issue::Scan, "the scan included protected workspace data"));
        }
    }
    // A malformed construct can be shown as an unassigned unit. An incomplete
    // manuscript would instead make absent units look like deletions.
    if !sources.contains(root) || diagnostics.iter().any(|item| {
        incomplete_source_set(item)
            || item.kind == DiagnosticKind::Incomplete && item.message == r"missing \begin{document}"
    }) {
        let mut failure = Failure::new(Issue::Scan, "Tojihimo did not read a complete manuscript.");
        failure.issue.diagnostics = diagnostics.into_iter().map(|item| wire_diagnostic(base, item)).collect();
        return Err(failure);
    }
    let projecting = Instant::now();
    let diagnostics = diagnostics.into_iter().map(|item| wire_diagnostic(base, item)).collect();
    let from_empty_map = map.units.is_empty() && map.retired.is_empty();
    let mut view = project_view(&current, diagnostics, from_empty_map);
    view.math_macros = macros.definitions;
    let project_ms = projecting.elapsed().as_secs_f64() * 1000.0;
    if superseded(&sources) {
        return Ok(None);
    }

    let saving = Instant::now();
    let changed = saved != current.patch;
    if initializing {
        // Stage both before exposing either. A crash between the two publishes
        // leaves an incomplete pair, which a later open reports without repair.
        let map = StagedJson::new(&paths.map, &map).map_err(|error| Failure::new(Issue::Storage, error))?;
        let patch = StagedJson::new(&paths.patch, &current.patch).map_err(|error| Failure::new(Issue::Storage, error))?;
        map.publish_new().map_err(|error| Failure::new(Issue::Storage, error))?;
        patch.publish_new().map_err(|error| Failure::new(Issue::Storage, error))?;
    } else if changed {
        StagedJson::new(&paths.patch, &current.patch)
            .and_then(StagedJson::publish_synced)
            .map_err(|error| Failure::new(Issue::Storage, error))?;
    }

    let persist_ms = saving.elapsed().as_secs_f64() * 1000.0;
    tracing::debug!(units = view.units.len(), read_ms, current_ms, project_ms, persist_ms,
        patch_written = initializing || changed, "source cards scan timings");
    Ok(Some(Scan { view, sources, macro_paths }))
}

fn incomplete_source_set(diagnostic: &TexDiagnostic) -> bool {
    diagnostic.severity == Severity::Error && matches!(
        diagnostic.kind,
        DiagnosticKind::Io | DiagnosticKind::InvalidUtf8 | DiagnosticKind::InvalidInput
            | DiagnosticKind::InputCycle | DiagnosticKind::Limit
    )
}

fn project_view(current: &CurrentView, diagnostics: Vec<SourceCardDiagnostic>, from_empty_map: bool) -> View {
    let text_by_source: HashMap<_, _> = current.snapshot.sources.iter()
        .map(|source| (source.path.as_str(), source.original_text.as_str())).collect();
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
            &text_by_source[span.source_path.as_str()][span.range.start..span.range.end]
        }).collect();
        let spans: Vec<_> = unit.positions.iter().map(|span| wire_span(&span.source_path, &span.range)).collect();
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
    let source_revisions = text_by_source.into_iter().map(|(path, text)| (
        path.to_owned(),
        SourceRevision { bytes: text.len(), hash: Sha256::digest(text.as_bytes()).into() },
    )).collect();
    let initial_additions = from_empty_map && !units.is_empty() && pending_count == units.len()
        && units.iter().all(|unit| unit.index.statuses == [SourceCardStatus::Added]);
    View { units, missing, blocked, diagnostics, pending_count, initial_additions, source_revisions,
        math_macros: Arc::default() }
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

fn wire_diagnostic(base: &Path, item: &TexDiagnostic) -> SourceCardDiagnostic {
    let path = item.path.strip_prefix(base).unwrap_or(&item.path);
    SourceCardDiagnostic {
        span: wire_span(&super::wire_path(path), &item.range),
        message: item.message.clone(),
        kind: match item.kind {
            DiagnosticKind::Io => SourceCardDiagnosticKind::Io,
            DiagnosticKind::InvalidUtf8 => SourceCardDiagnosticKind::InvalidUtf8,
            DiagnosticKind::InvalidInput => SourceCardDiagnosticKind::InvalidInput,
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
